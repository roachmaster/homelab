//! Typed ingress for notifications from an admitted proxy channel.

use std::sync::atomic::AtomicBool;

pub(crate) struct ProxyNotice {
    pub channel: String,
    pub payload: String,
    pub pid: i32,
}

pub(crate) trait ProxyNotificationClient: Send + Sync {
    fn health(&self) -> bool;

    fn listen(
        &self,
        channel: &str,
        stop: &AtomicBool,
        notice: &(dyn Fn(ProxyNotice) + Send + Sync),
        ready: &(dyn Fn(bool) + Send + Sync),
    );
}
