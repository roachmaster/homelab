//! PostgreSQL LISTEN transport shared by the Forge store wakeup clients.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::task::Poll;
use std::time::Duration;

use tokio::runtime::{Builder, Runtime};
use tokio_postgres::{AsyncMessage, Client};

use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{Wake, WakeChannel, WakeProvider, WakeSubscription};

pub(crate) struct NativeWakeProvider {
    config: PgConfig,
    channel: WakeChannel,
}

impl NativeWakeProvider {
    pub(crate) fn new(config: PgConfig, channel: WakeChannel) -> Self {
        Self { config, channel }
    }
}

fn unavailable(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::Unavailable(error.to_string())
}

impl WakeProvider for NativeWakeProvider {
    fn subscribe(&self) -> Result<Box<dyn WakeSubscription>, AdapterError> {
        let channel = match self.channel {
            WakeChannel::CiEvents => forge_ci_common::store::NOTIFY_CHANNEL,
            WakeChannel::Publication => "forge_coding_jobs",
            WakeChannel::Gpu => "forge_agent_jobs",
        };
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(unavailable)?;
        let (client, mut connection) = runtime
            .block_on(super::open(&self.config.to_tokio_config()))
            .map_err(unavailable)?;
        let (sender, receiver) = mpsc::channel();
        let driver = runtime.spawn(std::future::poll_fn(move |cx| loop {
            match connection.poll_message(cx) {
                Poll::Ready(Some(Ok(AsyncMessage::Notification(_)))) => {
                    if sender.send(()).is_err() {
                        return Poll::Ready(());
                    }
                }
                Poll::Ready(Some(Ok(_))) => {}
                Poll::Ready(Some(Err(_))) | Poll::Ready(None) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }));
        runtime.block_on(super::schema_check::check(&client, &self.config.user))?;
        runtime
            .block_on(client.simple_query(&format!("LISTEN {channel}")))
            .map_err(unavailable)?;
        Ok(Box::new(NativeWakeSubscription {
            _runtime: runtime,
            _client: client,
            _driver: driver,
            receiver,
        }))
    }
}

struct NativeWakeSubscription {
    _runtime: Runtime,
    _client: Client,
    _driver: tokio::task::JoinHandle<()>,
    receiver: Receiver<()>,
}

impl WakeSubscription for NativeWakeSubscription {
    fn wait(&mut self, timeout: Duration) -> Wake {
        if timeout.is_zero() {
            return Wake::Timeout;
        }
        match self.receiver.recv_timeout(timeout) {
            Ok(()) => {
                while self.receiver.try_recv().is_ok() {}
                Wake::Signal
            }
            Err(RecvTimeoutError::Timeout) => Wake::Timeout,
            Err(RecvTimeoutError::Disconnected) => Wake::Disconnected,
        }
    }
}
