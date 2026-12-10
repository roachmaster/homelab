//! JetStream `FORGE_TASKS` (`consumer = "mac-drive-ingest"`) pull consumer and acknowledgment
//! boundary with automatic credential reload on broker reconnect.

use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, Delivery, JetStreamSession, PullClient, PullRequest,
};
use forge_core::io_client::IoClient;
use forge_work::drive_packet::MAC_DRIVE_INGEST_PROFILE;
use forge_work::event_delivery::TASK_STREAM;
use std::path::{Path, PathBuf};
use std::time::Duration;

const WORKER_INBOX: &str = "_INBOX.FORGE.WORKER.MAC_DRIVE_INGEST";

/// Single unacknowledged broker delivery with `InProgress`, `ACK`, and `NAK` controls.
pub trait MacDriveDelivery {
    fn subject(&self) -> &str;
    fn payload(&self) -> &[u8];
    fn progress(&self) -> Result<(), String>;
    fn ack(&self) -> Result<(), String>;
    fn retry_after(&self, delay: Duration) -> Result<(), String>;
}

/// Driven broker port for pulling `mac-drive-ingest` notifications from NATS JetStream.
pub trait MacDriveBrokerPort {
    fn pull_next(
        &mut self,
        wait: Duration,
    ) -> Result<Option<Box<dyn MacDriveDelivery + '_>>, String>;
}

struct LiveJetStreamDelivery<'a> {
    session: &'a JetStreamSession,
    delivery: Delivery,
}

impl MacDriveDelivery for LiveJetStreamDelivery<'_> {
    fn subject(&self) -> &str {
        self.delivery.subject()
    }

    fn payload(&self) -> &[u8] {
        self.delivery.payload()
    }

    fn progress(&self) -> Result<(), String> {
        AcknowledgeClient {
            session: self.session,
            delivery: &self.delivery,
        }
        .progress()
        .map_err(|e| e.to_string())
    }

    fn ack(&self) -> Result<(), String> {
        AcknowledgeClient {
            session: self.session,
            delivery: &self.delivery,
        }
        .execute(())
        .map_err(|e| e.to_string())
    }

    fn retry_after(&self, delay: Duration) -> Result<(), String> {
        AcknowledgeClient {
            session: self.session,
            delivery: &self.delivery,
        }
        .retry_after(delay)
        .map_err(|e| e.to_string())
    }
}

/// Production NATS JetStream consumer pulling `FORGE_TASKS` (`mac-drive-ingest`) as `worker`.
pub struct JetStreamMacDriveBroker {
    endpoint: String,
    credential_dir: PathBuf,
    session: Option<JetStreamSession>,
}

impl JetStreamMacDriveBroker {
    pub fn new(endpoint: impl Into<String>, credential_dir: &Path) -> Self {
        Self {
            endpoint: endpoint.into(),
            credential_dir: credential_dir.to_path_buf(),
            session: None,
        }
    }

    fn ensure_connected(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        let user_raw = std::fs::read_to_string(self.credential_dir.join("username"))
            .map_err(|_| "JetStream worker username credential unavailable")?;
        let pass_raw = std::fs::read_to_string(self.credential_dir.join("password"))
            .map_err(|_| "JetStream worker password credential unavailable")?;
        let username = user_raw.trim();
        let password = pass_raw.trim();
        if username != "worker" || password.is_empty() || password.len() > 1024 {
            return Err("invalid JetStream worker credentials".into());
        }
        let session = JetStreamSession::connect(
            &self.endpoint,
            Credentials {
                username: username.to_string(),
                password: password.to_string(),
            },
            WORKER_INBOX,
        )
        .map_err(|e| e.to_string())?;
        self.session = Some(session);
        Ok(())
    }
}

impl MacDriveBrokerPort for JetStreamMacDriveBroker {
    fn pull_next(
        &mut self,
        wait: Duration,
    ) -> Result<Option<Box<dyn MacDriveDelivery + '_>>, String> {
        if let Err(err) = self.ensure_connected() {
            self.session = None;
            return Err(err);
        }
        let pull_result = {
            let session = self.session.as_ref().expect("connected JetStream session");
            PullClient(session).execute(PullRequest {
                stream: TASK_STREAM,
                consumer: MAC_DRIVE_INGEST_PROFILE.to_string(),
                wait,
            })
        };
        let delivery = match pull_result {
            Ok(Some(delivery)) => delivery,
            Ok(None) => return Ok(None),
            Err(err) => {
                self.session = None;
                return Err(err.to_string());
            }
        };
        let session = self.session.as_ref().expect("connected JetStream session");
        Ok(Some(Box::new(LiveJetStreamDelivery { session, delivery })))
    }
}
