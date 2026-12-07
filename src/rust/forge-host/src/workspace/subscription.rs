//! Workspace notifications wake the trusted per-assignment coordinator. They
//! carry no checkout path, lease, or authoritative revision.
use crate::workspace_wake::{Request, SOCKET};
use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, JetStreamSession, PullClient, PullRequest,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    DeliveryEvent, DeliveryKind, WORKSPACE_STREAM, WORKSPACE_SUBJECT,
};
use std::{
    fs,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::Duration,
};

const SECRET: &str = "/run/forge-workspace-nats";
const ENDPOINT: &str = "nats://forge-jetstream.cicd.svc.cluster.local:4222";

/// ACK only after the installed coordinator has observed its current durable state.
/// Unrelated project hints can be acknowledged on this broadcast subscription.
fn acknowledge_after_turn(
    subject: &str,
    payload: &[u8],
    project: &str,
    turn: impl FnOnce() -> bool,
) -> Result<bool, String> {
    if subject != WORKSPACE_SUBJECT {
        return Err("unexpected workspace subject".into());
    }
    let event = DeliveryEvent::from_payload(payload).map_err(|e| e.to_string())?;
    match event.kind {
        DeliveryKind::WorkspaceWake { project: target } => Ok(target != project || turn()),
        _ => Err("unexpected workspace notification".into()),
    }
}

fn connect(agent: &str) -> Result<JetStreamSession, String> {
    let root = Path::new(SECRET);
    let user = fs::read_to_string(root.join("username"))
        .map_err(|_| "workspace broker credential unavailable")?;
    let password = fs::read_to_string(root.join("password"))
        .map_err(|_| "workspace broker credential unavailable")?;
    let expected = format!("workspace-{agent}");
    if user.trim() != expected || password.trim().is_empty() || password.len() > 1024 {
        return Err("invalid workspace broker credential".into());
    }
    JetStreamSession::connect(
        ENDPOINT,
        Credentials {
            username: expected,
            password: password.trim().into(),
        },
        &format!("_INBOX.FORGE.WORKSPACE.{}", agent.to_ascii_uppercase()),
    )
    .map_err(|e| e.to_string())
}

fn observe(session: &JetStreamSession, agent: &str) -> Result<(), String> {
    let Some(delivery) = PullClient(session)
        .execute(PullRequest {
            stream: WORKSPACE_STREAM,
            consumer: agent.into(),
            wait: Duration::from_secs(1),
        })
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let ack = AcknowledgeClient {
        session,
        delivery: &delivery,
    };
    deliver(
        delivery.subject(),
        delivery.payload(),
        Path::new(SOCKET),
        |delay| {
            match delay {
                None => ack.execute(()),
                Some(wait) => ack.retry_after(wait),
            }
            .map_err(|err| err.to_string())
        },
    )
}

/// A durable consumer settles its message only after the socket handler replies.
fn deliver(
    subject: &str,
    payload: &[u8],
    socket: &Path,
    settle: impl FnOnce(Option<Duration>) -> Result<(), String>,
) -> Result<(), String> {
    match acknowledge_after_turn(subject, payload, "homelab", || {
        Request::Turn.send(socket).unwrap_or(false)
    }) {
        Ok(true) => settle(None),
        Ok(false) => settle(Some(Duration::from_secs(5))),
        Err(e) => {
            settle(Some(Duration::from_secs(30)))?;
            Err(e)
        }
    }
}

/// A failed broker or missing enrollment leaves the proxy's normal reconnect
/// discovery active. Re-open the projected credentials on every new connection.
pub fn listen(agent: &str, stop: Receiver<()>) {
    let mut session = None;
    let mut recovering = false;
    while matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
        let result = (|| {
            if session.is_none() {
                session = Some(connect(agent)?);
            }
            observe(
                session.as_ref().expect("connected workspace subscriber"),
                agent,
            )
        })();
        match result {
            Ok(()) => recovering = false,
            Err(err) => {
                if !recovering {
                    eprintln!("workspace broker unavailable: {err}; polling continues");
                }
                recovering = true;
                session = None;
                if stop.recv_timeout(Duration::from_secs(5)) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/workspace_subscription.rs"]
mod tests;
