//! Per-key and global failed-attempt rate limiting for authentication.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

struct LimiterState {
    attempts: HashMap<String, Vec<f64>>,
    locked_until: HashMap<String, f64>,
    global: Vec<f64>,
}

/// FailureLimiter: locks out a client key after repeated
/// authentication failures; a global ceiling limits total failed
/// attempts regardless of key.
pub struct FailureLimiter {
    failures: i64,
    window: f64,
    lockout: f64,
    global_limit: usize,
    base: Instant,
    state: Mutex<LimiterState>,
}

impl FailureLimiter {
    pub fn new(
        failures: i64,
        window_seconds: i64,
        lockout_seconds: i64,
        global_failures_per_minute: i64,
    ) -> Self {
        FailureLimiter {
            failures,
            window: window_seconds as f64,
            lockout: lockout_seconds as f64,
            global_limit: global_failures_per_minute.max(0) as usize,
            base: Instant::now(),
            state: Mutex::new(LimiterState {
                attempts: HashMap::new(),
                locked_until: HashMap::new(),
                global: Vec::new(),
            }),
        }
    }

    fn now(&self) -> f64 {
        self.base.elapsed().as_secs_f64()
    }

    /// Seconds until `key` may try again, or 0 when not limited.
    pub fn retry_after(&self, key: &str) -> i64 {
        let now = self.now();
        let mut state = self.state.lock().expect("limiter lock");
        state.global.retain(|moment| now - moment < 60.0);
        let until = state.locked_until.get(key).copied().unwrap_or(0.0);
        if until > now {
            return ((until - now + 0.999) as i64).max(1);
        }
        state.locked_until.remove(key);
        if state.global.len() >= self.global_limit {
            let oldest = state.global.first().copied().unwrap_or(now);
            return ((60.0 - (now - oldest) + 0.999) as i64).max(1);
        }
        0
    }

    pub fn record_failure(&self, key: &str) {
        let now = self.now();
        let mut state = self.state.lock().expect("limiter lock");
        state.global.push(now);
        let mut attempts: Vec<f64> = state
            .attempts
            .get(key)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|moment| now - moment < self.window)
            .collect();
        attempts.push(now);
        if attempts.len() as i64 >= self.failures {
            state
                .locked_until
                .insert(key.to_string(), now + self.lockout);
            attempts = Vec::new();
        }
        state.attempts.insert(key.to_string(), attempts);
        if state.attempts.len() > 10_000 {
            let window = self.window;
            state
                .attempts
                .retain(|_, moments| moments.last().is_some_and(|last| now - last < window));
            state.locked_until.retain(|_, until| *until > now);
        }
    }

    pub fn record_success(&self, key: &str) {
        self.state
            .lock()
            .expect("limiter lock")
            .attempts
            .remove(key);
    }
}

impl Default for FailureLimiter {
    fn default() -> Self {
        Self::new(10, 60, 300, 120)
    }
}
