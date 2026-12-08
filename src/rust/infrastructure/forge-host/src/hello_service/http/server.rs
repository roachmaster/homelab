//! Thread-safe listener and accept loop for the hello service.

use super::connection::handle_connection;
use crate::hello_service::config::HelloConfig;
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const ACCEPT_POLL_MS: u64 = 50;

/// Thread-safe control handle for an active [`HelloServer`].
#[derive(Clone)]
pub struct HelloServer {
    config: Arc<HelloConfig>,
    addr: SocketAddr,
    listener: Arc<TcpListener>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl HelloServer {
    /// Validate configuration and bind the TCP listener.
    pub fn bind(config: HelloConfig) -> Result<Self, String> {
        config.validate()?;
        let listener = TcpListener::bind(config.bind_addr)
            .map_err(|e| format!("bind {}: {e}", config.bind_addr))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;
        Ok(Self {
            config: Arc::new(config),
            addr,
            listener: Arc::new(listener),
            ready: Arc::new(AtomicBool::new(true)),
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    pub fn shutdown(&self) {
        self.ready.store(false, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub fn ready_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.ready)
    }

    /// Run the synchronous accept loop until [`Self::shutdown`] is invoked.
    pub fn serve_until_shutdown(&self) -> Result<(), String> {
        while !self.stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = handle_connection(
                        &mut stream,
                        &self.config,
                        self.ready.load(Ordering::SeqCst),
                    );
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
                }
                Err(err) => {
                    return Err(format!("accept error: {err}"));
                }
            }
        }
        Ok(())
    }
}
