//! Run the PostgreSQL outbox relay as a Forge microservice.

use forge_clients::jetstream::{Credentials, JetStreamSession};
use forge_postgres::{
    boot::jetstream_relay::{consume_advisory, Publisher},
    jetstream_outbox::{PgDeliveryAlerts, PgOutbox},
    kernel_outbox::{step_dual_relays, PgKernelOutbox},
    PgConfig,
};
use forge_work::event_delivery::{DeliveryError, OutboxRelay, RelayRetry};
use std::{
    fs, io,
    path::Path,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const CREDENTIAL_DIR: &str = "/run/forge-relay-nats";
const READY: &str = "/run/forge-relay-state/ready";
const BATCH: usize = 16;

fn env(name: &str) -> Result<String, String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is required"))
}

fn credential(name: &str) -> Result<String, String> {
    let bytes = fs::read_to_string(Path::new(CREDENTIAL_DIR).join(name))
        .map_err(|_| format!("JetStream {name} is unavailable"))?;
    let value = bytes.trim();
    if value.is_empty() || value.len() > 1024 {
        return Err(format!("JetStream {name} has an invalid length"));
    }
    Ok(value.into())
}

fn clear_ready() -> io::Result<()> {
    match fs::remove_file(READY) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn run() -> Result<(), String> {
    clear_ready().map_err(|_| "cannot clear relay readiness".to_string())?;
    let owner = env("FORGE_RELAY_OWNER")?;
    let endpoint = env("FORGE_RELAY_NATS_URL")?;
    let mut pg = PgConfig::new(owner);
    pg.host = "/run/postgresql".into();
    pg.user = "forge_event_relay".into();

    let stopped = Arc::new(AtomicBool::new(false));
    let signal_stop = Arc::clone(&stopped);
    let main = thread::current();
    ctrlc::set_handler(move || {
        signal_stop.store(true, Ordering::Relaxed);
        main.unpark();
    })
    .map_err(|_| "cannot install relay shutdown handler".to_string())?;

    let session = JetStreamSession::connect(
        &endpoint,
        Credentials {
            username: credential("username")?,
            password: credential("password")?,
        },
        "_INBOX.FORGE.PUBLISHER",
    )
    .map_err(|error| error.to_string())?;
    session.check_streams().map_err(|error| error.to_string())?;
    let kernel_relay = OutboxRelay::new(PgKernelOutbox::new(pg.clone()), Publisher(&session));
    let relay = OutboxRelay::new(PgOutbox::new(pg.clone()), Publisher(&session));
    let alerts = PgDeliveryAlerts(PgOutbox::new(pg.clone()));
    let mut advisory_retry = RelayRetry::default();
    let mut next_advisory = Instant::now();
    let workspaces = OutboxRelay::new(PgOutbox::new(pg).workspace_wakeups(), Publisher(&session));
    let mut retry = RelayRetry::default();
    let mut kernel_retry = RelayRetry::default();
    let mut next_kernel = Instant::now();
    let mut next_prune = Instant::now();
    let mut workspace_retry = RelayRetry::default();
    let mut next_workspace = Instant::now();
    while !stopped.load(Ordering::Relaxed) {
        let mut kernel_published = 0usize;
        let turn = session
            .check_connection()
            .map_err(|error| DeliveryError::Publisher(error.to_string()))
            .and_then(|()| {
                let dual = step_dual_relays(
                    Instant::now(),
                    &mut kernel_retry,
                    &mut next_kernel,
                    || relay.run_once(BATCH),
                    || kernel_relay.run_once(BATCH),
                );
                if let Some(msg) = dual.kernel_log {
                    eprintln!("{msg}");
                }
                if let Some(Ok(n)) = dual.kernel {
                    kernel_published = n;
                }
                dual.legacy.map(|legacy| legacy.max(kernel_published))
            });
        if Instant::now() >= next_workspace {
            match workspaces.run_once(BATCH) {
                Ok(_) => {
                    workspace_retry.reset();
                    next_workspace = Instant::now();
                }
                Err(error) => {
                    if !workspace_retry.recovering() {
                        eprintln!("forge-event-relay workspace wakeups: {error}");
                    }
                    next_workspace = Instant::now() + workspace_retry.failure_delay();
                }
            }
        }
        if Instant::now() >= next_advisory {
            if let Err(error) = consume_advisory(&session, &alerts) {
                if !advisory_retry.recovering() {
                    eprintln!("forge-event-relay delivery advisory: {error}");
                }
                next_advisory = Instant::now() + advisory_retry.failure_delay();
            } else {
                advisory_retry.reset();
                next_advisory = Instant::now();
            }
        }
        if Instant::now() >= next_prune {
            if let Err(error) = kernel_relay.prune_confirmed(BATCH) {
                eprintln!("forge-event-relay kernel retention: {error}");
            }
            if let Err(error) = relay.prune_confirmed(BATCH) {
                eprintln!("forge-event-relay retention: {error}");
            }
            next_prune = Instant::now() + Duration::from_secs(60);
        }
        match turn {
            Ok(published) => {
                if advisory_retry.recovering() {
                    clear_ready().map_err(|_| "cannot clear advisory readiness".to_string())?;
                } else if retry.recovering() || !Path::new(READY).is_file() {
                    fs::write(READY, b"ready\n")
                        .map_err(|_| "cannot record relay readiness".to_string())?;
                }
                retry.reset();
                if published < BATCH {
                    thread::park_timeout(Duration::from_secs(1));
                }
            }
            Err(error) => {
                clear_ready().map_err(|_| "cannot clear relay readiness".to_string())?;
                if !retry.recovering() {
                    eprintln!("forge-event-relay: {error}");
                }
                thread::park_timeout(retry.failure_delay());
            }
        }
    }
    clear_ready().map_err(|_| "cannot clear relay readiness".to_string())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("forge-event-relay: {error}");
            ExitCode::FAILURE
        }
    }
}
