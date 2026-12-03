use super::{catalog, Caller, Proxy, ProxyError};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
struct Channel {
    sequence: u64,
    messages: VecDeque<(u64, Value)>,
    ready: bool,
}
struct State {
    channels: BTreeMap<String, Channel>,
    cursors: BTreeMap<(String, String), u64>,
}
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    stop: AtomicBool,
}
/// One fixed LISTEN connection per channel; cursors are independent per configured caller.
pub struct Notifications {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

fn channel_names() -> impl Iterator<Item = &'static str> {
    catalog()["notify_channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|channel| channel.as_str().unwrap())
}

fn record_notification(shared: &Shared, listener: &str, channel: &str, payload: &str, pid: i32) {
    if channel != listener || payload.len() > 8192 {
        return;
    }
    if let Ok(mut state) = shared.state.lock() {
        let queue = state.channels.get_mut(listener).unwrap();
        queue.sequence = queue.sequence.saturating_add(1);
        queue.messages.push_back((
            queue.sequence,
            json!({"channel": channel, "payload": payload, "pid": pid}),
        ));
        while queue.messages.len() > 1000 {
            queue.messages.pop_front();
        }
        shared.wake.notify_all();
    }
}

impl Notifications {
    pub(super) fn new() -> Self {
        let channels = channel_names()
            .map(|name| {
                let queue = Channel {
                    sequence: 0,
                    messages: VecDeque::new(),
                    ready: false,
                };
                (name.to_owned(), queue)
            })
            .collect();
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    channels,
                    cursors: BTreeMap::new(),
                }),
                wake: Condvar::new(),
                stop: AtomicBool::new(false),
            }),
            threads: Vec::new(),
        }
    }

    pub fn start(proxy: &Proxy) -> Result<Self, ProxyError> {
        let database = proxy.native_database().ok_or(ProxyError::Database)?;
        let mut hub = Self::new();
        for name in channel_names().map(str::to_owned) {
            let shared = hub.shared.clone();
            let config = database.pg_config("forge_pg_proxy");
            let runtime = database.runtime.clone();
            hub.threads.push(std::thread::spawn(move || {
                while !shared.stop.load(Ordering::Acquire) {
                    runtime.block_on(async {
                        let Ok((client, mut connection)) =
                            config.connect(tokio_postgres::NoTls).await
                        else {
                            return;
                        };
                        let signal = shared.clone();
                        let label = name.clone();
                        let messages = async move {
                            while !signal.stop.load(Ordering::Acquire) {
                                let message = tokio::time::timeout(
                                    Duration::from_millis(250),
                                    std::future::poll_fn(|cx| connection.poll_message(cx)),
                                )
                                .await;
                                match message {
                                    Ok(Some(Ok(tokio_postgres::AsyncMessage::Notification(
                                        note,
                                    )))) => {
                                        record_notification(
                                            &signal,
                                            &label,
                                            note.channel(),
                                            note.payload(),
                                            note.process_id(),
                                        );
                                    }
                                    Ok(Some(Err(_))) | Ok(None) => break,
                                    _ => {}
                                }
                            }
                        };
                        let driver = tokio::spawn(messages);
                        let command = format!("LISTEN {name}");
                        if tokio::time::timeout(
                            Duration::from_secs(5),
                            client.batch_execute(&command),
                        )
                        .await
                        .is_ok_and(|r| r.is_ok())
                        {
                            if let Ok(mut state) = shared.state.lock() {
                                state.channels.get_mut(&name).unwrap().ready = true;
                                shared.wake.notify_all();
                            }
                            while !shared.stop.load(Ordering::Acquire) && !driver.is_finished() {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                            }
                        }
                        driver.abort();
                        let _ = driver.await;
                        drop(client);
                        if let Ok(mut state) = shared.state.lock() {
                            state.channels.get_mut(&name).unwrap().ready = false;
                            shared.wake.notify_all();
                        }
                    });
                    for _ in 0..20 {
                        if shared.stop.load(Ordering::Acquire) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut state = hub.shared.state.lock().map_err(|_| ProxyError::Closed)?;
        while !state.channels.values().all(|c| c.ready) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(state);
                return Err(ProxyError::Database);
            }
            state = hub
                .shared
                .wake
                .wait_timeout(state, remaining)
                .map_err(|_| ProxyError::Closed)?
                .0;
        }
        drop(state);
        Ok(hub)
    }
    pub fn wait(&self, c: &Caller, channel: &str, timeout: f64) -> Result<Value, ProxyError> {
        if !timeout.is_finite() || !(0.0..=30.0).contains(&timeout) {
            return Err(ProxyError::Invalid);
        }
        if !c.allows("subscribe", channel) {
            return Err(ProxyError::Forbidden);
        }
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        let mut state = self.shared.state.lock().map_err(|_| ProxyError::Closed)?;
        let key = (c.name.clone(), channel.to_owned());
        loop {
            if self.shared.stop.load(Ordering::Acquire) {
                return Err(ProxyError::Closed);
            }
            let cursor = state.cursors.get(&key).copied().unwrap_or(0);
            let ch = state.channels.get(channel).ok_or(ProxyError::Invalid)?;
            if !ch.ready {
                return Err(ProxyError::Database);
            }
            let notes: Vec<Value> = ch
                .messages
                .iter()
                .filter(|(seq, _)| *seq > cursor)
                .map(|(_, v)| v.clone())
                .collect();
            let seq = ch.sequence;
            if !notes.is_empty() || Instant::now() >= deadline {
                state.cursors.insert(key, seq);
                return Ok(json!({"notifications":notes}));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            state = self
                .shared
                .wake
                .wait_timeout(state, remaining)
                .map_err(|_| ProxyError::Closed)?
                .0;
        }
    }
    pub(crate) fn stop_waiters(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_all();
    }
    pub fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
impl Drop for Notifications {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
#[path = "notifications_test.rs"]
mod tests;
