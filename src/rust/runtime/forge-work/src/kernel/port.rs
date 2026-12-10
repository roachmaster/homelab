//! Driven `IoClient` port contract for `MemoryKernelStore` and `PgKernelStore`.

use super::fsm::{StartOrchestrationCommand, TransitionCommand};
use super::types::{
    ArtifactBlob, OrchestrationHead, OutboxRecord, OutboxWakeup, SubEventRecord,
};
use uuid::Uuid;

/// Receipt returned after committing or idempotently replaying a kernel event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedEvent {
    pub head: OrchestrationHead,
    pub event: SubEventRecord,
    pub replayed: bool,
}

/// Queue-claiming specification matching `FOR UPDATE SKIP LOCKED` semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimSpec {
    pub queue: String,
    pub holder: String,
    pub lease_token: Uuid,
    pub sub_event_id: Uuid,
    pub node_name: String,
    pub idempotency_key: String,
    pub lease_ttl_secs: u64,
    pub now_unix_ms: i64,
}

/// Narrow typed persistence requests executed by `MemoryKernelStore` and `PgKernelStore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelStoreRequest {
    /// Atomically create a new orchestration (`seq = 1`, `Starting`) with optional artifact/outbox.
    Start {
        command: StartOrchestrationCommand,
        artifact: Option<ArtifactBlob>,
        wakeup: Option<OutboxWakeup>,
        now_unix_ms: i64,
    },
    /// Claim the oldest eligible `Queued` or expired-`Leased` orchestration on `spec.queue`.
    ClaimNext(ClaimSpec),
    /// Deterministically claim one targeted `correlation_id` on `spec.queue` (`Queued` or expired).
    ClaimById {
        correlation_id: Uuid,
        spec: ClaimSpec,
    },
    /// Extend `lease_expires_at` on an active `Leased` head without appending a `sub_events` row.
    RenewLease {
        correlation_id: Uuid,
        lease_token: Uuid,
        lease_ttl_secs: u64,
        now_unix_ms: i64,
    },
    /// Apply one CAS-fenced (`expected_version`, `expected_last_seq`) transition.
    Transition {
        correlation_id: Uuid,
        expected_version: i64,
        expected_last_seq: i64,
        command: TransitionCommand,
        artifact: Option<ArtifactBlob>,
        wakeup: Option<OutboxWakeup>,
        now_unix_ms: i64,
    },
    /// Load `OrchestrationHead` and `SubEventRecord`s (`seq > after_seq`) ordered by `seq ASC`.
    LoadTimeline {
        correlation_id: Uuid,
        after_seq: i64,
    },
    /// List direct child orchestrations for `parent_correlation_id` ordered by creation.
    ListChildren {
        parent_correlation_id: Uuid,
    },
    /// Store a content-addressed artifact idempotently (`ON CONFLICT (sha256) DO NOTHING`).
    StoreArtifact(ArtifactBlob),
    /// Load a content-addressed artifact by lowercase 64-hex SHA-256 digest.
    LoadArtifact {
        sha256: String,
    },
    /// Reserve up to `limit` unconfirmed outbox wakeups for `relay_session`.
    ReserveOutbox {
        relay_session: Uuid,
        limit: usize,
        lease_ttl_secs: u64,
        now_unix_ms: i64,
    },
    /// Confirm JetStream publication for `outbox_seqs` held by `relay_session`.
    ConfirmOutbox {
        relay_session: Uuid,
        outbox_seqs: Vec<i64>,
        now_unix_ms: i64,
    },
    /// Prune up to `limit` confirmed outbox rows without touching `sub_events`.
    PruneOutbox {
        limit: usize,
    },
}

/// Typed responses returned by `KernelStoreRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelStoreResponse {
    Committed(CommittedEvent),
    Claimed(Option<CommittedEvent>),
    LeaseRenewed(Option<OrchestrationHead>),
    Timeline {
        head: OrchestrationHead,
        events: Vec<SubEventRecord>,
    },
    Children(Vec<OrchestrationHead>),
    ArtifactStored {
        sha256: String,
    },
    ArtifactLoaded(Option<ArtifactBlob>),
    OutboxReserved(Vec<OutboxRecord>),
    OutboxConfirmed {
        confirmed_count: usize,
    },
    OutboxPruned {
        pruned_count: usize,
    },
}
