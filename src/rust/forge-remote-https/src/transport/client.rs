//! Sequential mTLS client for one configured target. One owner holds one private
//! runtime and serves one request at a time.

use super::protocol::{
    bounded_body, check_completed_deadline, remaining, Busy, MEDIA, MAX_HTTP_BUFFER,
    MAX_HTTP_HEADERS, PATH,
};
use crate::{assembly::Limits, gateway::RequestMetadata, wire};
use forge_core::io_client::IoClient;
use forge_remote::{now_unix_ms, NodeCall, NodeReply, RemoteError, Target};
use http_body_util::Full;
use hyper::{
    body::Bytes,
    client::conn::http1 as client_http1,
    Request, StatusCode,
};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::{cell::Cell, net::SocketAddr, sync::Arc, time::Instant};
use tokio::{net::TcpStream, runtime::Runtime, time::timeout};
use tokio_rustls::TlsConnector;

pub struct HttpsClient {
    address: SocketAddr,
    server_name: ServerName<'static>,
    target: Target,
    tls: Arc<rustls::ClientConfig>,
    limits: Limits,
    runtime: Option<Runtime>,
    busy: Cell<bool>,
}
impl HttpsClient {
    pub(crate) fn new(
        address: SocketAddr,
        server_name: ServerName<'static>,
        target: Target,
        tls: Arc<rustls::ClientConfig>,
        limits: Limits,
        runtime: Runtime,
    ) -> Self {
        Self {
            address,
            server_name,
            target,
            tls,
            limits,
            runtime: Some(runtime),
            busy: Cell::new(false),
        }
    }
}
impl IoClient for HttpsClient {
    type Request = NodeCall;
    type Response = NodeReply;
    type Error = RemoteError;
    fn execute(&self, call: NodeCall) -> Result<NodeReply, RemoteError> {
        let metadata = RequestMetadata {
            target: call.target.clone(),
            header: call.request.header.clone(),
            expires_unix_ms: call.expires_unix_ms,
        };
        let bytes = wire::encode_call(&call)?;
        let deadline = self.call_deadline(call.expires_unix_ms)?;
        let reply = self.exchange(&metadata, bytes, self.limits.max_body_bytes)?;
        let result = wire::decode_reply(&reply, &call);
        check_completed_deadline(deadline, call.expires_unix_ms)?;
        result
    }
}
impl HttpsClient {
    pub(crate) fn call_deadline(&self, expires: u64) -> Result<Instant, RemoteError> {
        if tokio::runtime::Handle::try_current().is_ok() || self.busy.get() {
            return Err(RemoteError::Unavailable);
        }
        Instant::now()
            .checked_add(remaining(expires, self.limits.connection_timeout)?)
            .ok_or(RemoteError::InvalidRequest)
    }
    pub(crate) fn exchange(
        &self,
        metadata: &RequestMetadata,
        bytes: Vec<u8>,
        max_response_bytes: usize,
    ) -> Result<Vec<u8>, RemoteError> {
        if tokio::runtime::Handle::try_current().is_ok() || self.busy.replace(true) {
            return Err(RemoteError::Unavailable);
        }
        let _guard = Busy(&self.busy);
        if metadata.target != self.target {
            return Err(RemoteError::WrongTarget);
        }
        let duration = remaining(metadata.expires_unix_ms, self.limits.connection_timeout)?;
        let projected_headers = wire::encode_headers(metadata)?;
        if bytes.len() > self.limits.max_body_bytes {
            return Err(RemoteError::Limit);
        }
        let sent = Cell::new(false);
        let deadline = Instant::now()
            .checked_add(duration)
            .ok_or(RemoteError::InvalidRequest)?;
        let result = self.runtime.as_ref().expect("owned runtime").block_on(async {
            timeout(duration, async {
                let socket = TcpStream::connect(self.address).await.map_err(|_| RemoteError::Transport { may_have_executed: false })?;
                let stream = TlsConnector::from(Arc::clone(&self.tls)).connect(self.server_name.clone(), socket).await.map_err(|_| RemoteError::Unauthenticated)?;
                let (mut sender, connection) = client_http1::Builder::new().max_headers(MAX_HTTP_HEADERS).max_buf_size(MAX_HTTP_BUFFER).handshake(TokioIo::new(stream)).await.map_err(|_| RemoteError::Transport { may_have_executed: false })?;
                let mut request = Request::builder().method("POST").uri(PATH).header("host", "forge").header("content-type", MEDIA).header("connection", "close").body(Full::new(Bytes::from(bytes))).map_err(|_| RemoteError::InvalidRequest)?;
                request.headers_mut().extend(projected_headers);
                let exchange = async {
                    // Sending may begin at the first poll. Conservatively mark it
                    // before polling, not after receiving a response.
                    sent.set(true);
                    let response = sender.send_request(request).await.map_err(|_| RemoteError::Transport { may_have_executed: true })?;
                    if response.status() != StatusCode::OK || response.headers().get("content-type").and_then(|v| v.to_str().ok()) != Some(MEDIA) { return Err(RemoteError::InvalidResponse); }
                    let bytes = bounded_body(response.into_body(), max_response_bytes).await?;
                    Ok(bytes)
                };
                tokio::pin!(connection);
                tokio::pin!(exchange);
                tokio::select! {
                    biased;
                    result = &mut exchange => result,
                    result = &mut connection => {
                        result.map_err(|_| RemoteError::Transport { may_have_executed: sent.get() })?;
                        exchange.await
                    }
                }
            }).await.unwrap_or_else(|_| Err(RemoteError::Deadline { may_have_executed: sent.get() }))
        });
        if sent.get() && (Instant::now() >= deadline || now_unix_ms()? >= metadata.expires_unix_ms)
        {
            return Err(RemoteError::Deadline {
                may_have_executed: true,
            });
        }
        result
    }
}

// No spawned/background work survives a call. Nonblocking shutdown also makes
// dropping an idle adapter from an async host safe; invoking it there is rejected.
impl Drop for HttpsClient {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
