//! Filesystem `IoClient` boundary for `forge_work::publication`.
//!
//! Unifies the crate's OS filesystem adapters (`durable_files`,
//! `identity_store`, `artifact_source`, and `jenkins_observer::ImmutableReader`)
//! behind one typed `IoClient` contract so callers and host tests can swap the
//! real filesystem for `boot::memory::MemoryPublicationFs`.

use crate::publication::artifact_identity::ArtifactManifest;
use crate::publication::artifact_source::{DirectoryArtifactSource, DirectorySourceConfig};
use crate::publication::durable_files::{durable_json_group, read_private};
use crate::publication::identity_store::{
    persist_identity_snapshot_bounded, read_identity_snapshot_bounded, IdentityStoreError,
};
use crate::publication::jenkins_observer::{ImmutableReader, ObserverReader};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

/// Prepared filesystem operation for publication adapters.
#[derive(Clone, Debug)]
pub enum PublicationFsRequest {
    ReadPrivate {
        path: PathBuf,
        maximum: usize,
        owner: Option<u32>,
    },
    WriteDurableJson {
        path: PathBuf,
        value: Value,
        group: Option<u32>,
        mode: u32,
    },
    /// Publish the immutable verifier bundle and its request as one replayable packet.
    PublishVerificationPacket {
        directory: PathBuf,
        group: u32,
        bundle: Vec<u8>,
        request: Vec<u8>,
    },
    ReadIdentitySnapshot {
        path: PathBuf,
        maximum: usize,
        owner: u32,
    },
    PersistIdentitySnapshot {
        path: PathBuf,
        value: Value,
        maximum: usize,
        owner: u32,
    },
    AcquireDirectoryArtifacts {
        config: DirectorySourceConfig,
    },
    ReadImmutable {
        path: PathBuf,
        maximum: usize,
    },
}

/// Typed outcome from a `PublicationFsRequest`.
#[derive(Clone, Debug)]
pub enum PublicationFsResponse {
    Bytes(Vec<u8>),
    Json(Value),
    Manifest(ArtifactManifest),
    Written,
}

/// Typed filesystem boundary error preserving identity-lock contention vs I/O failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicationFsError {
    Busy,
    Invalid(String),
    Io(String),
}

impl fmt::Display for PublicationFsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => write!(f, "identity persistence lock is busy"),
            Self::Invalid(msg) => write!(f, "invalid publication filesystem request: {msg}"),
            Self::Io(msg) => write!(f, "publication filesystem error: {msg}"),
        }
    }
}

impl Error for PublicationFsError {}

/// Production filesystem `IoClient` backed by `durable_files`, `identity_store`,
/// `DirectoryArtifactSource`, and `ImmutableReader`.
#[derive(Clone, Debug)]
pub struct SystemPublicationFs {
    state_root: PathBuf,
    max_snapshot_bytes: usize,
}

impl SystemPublicationFs {
    pub fn new(state_root: PathBuf, max_snapshot_bytes: usize) -> Self {
        Self {
            state_root,
            max_snapshot_bytes,
        }
    }

    pub fn state_root(&self) -> &std::path::Path {
        &self.state_root
    }

    pub fn max_snapshot_bytes(&self) -> usize {
        self.max_snapshot_bytes
    }
}

impl IoClient for SystemPublicationFs {
    type Request = PublicationFsRequest;
    type Response = PublicationFsResponse;
    type Error = PublicationFsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            PublicationFsRequest::ReadPrivate {
                path,
                maximum,
                owner,
            } => read_private(&path, maximum, owner)
                .map(PublicationFsResponse::Bytes)
                .map_err(PublicationFsError::Io),
            PublicationFsRequest::WriteDurableJson {
                path,
                value,
                group,
                mode,
            } => durable_json_group(&path, &value, group, mode)
                .map(|()| PublicationFsResponse::Written)
                .map_err(PublicationFsError::Io),
            PublicationFsRequest::PublishVerificationPacket {
                directory,
                group,
                bundle,
                request,
            } => crate::publication::durable_files::verification_packet::publish(
                &directory, group, &bundle, &request,
            )
            .map(|()| PublicationFsResponse::Written)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    PublicationFsError::Busy
                } else {
                    PublicationFsError::Io(e.to_string())
                }
            }),
            PublicationFsRequest::ReadIdentitySnapshot {
                path,
                maximum,
                owner,
            } => read_identity_snapshot_bounded(&path, maximum.min(self.max_snapshot_bytes), owner)
                .map(PublicationFsResponse::Json)
                .map_err(PublicationFsError::Io),
            PublicationFsRequest::PersistIdentitySnapshot {
                path,
                value,
                maximum,
                owner,
            } => persist_identity_snapshot_bounded(
                &path,
                &value,
                maximum.min(self.max_snapshot_bytes),
                owner,
            )
            .map(|()| PublicationFsResponse::Written)
            .map_err(|err| match err {
                IdentityStoreError::Busy => PublicationFsError::Busy,
                IdentityStoreError::Invalid(msg) => PublicationFsError::Invalid(msg),
            }),
            PublicationFsRequest::AcquireDirectoryArtifacts { config } => {
                DirectoryArtifactSource { config }
                    .acquire()
                    .map(PublicationFsResponse::Manifest)
                    .map_err(PublicationFsError::Io)
            }
            PublicationFsRequest::ReadImmutable { path, maximum } => ImmutableReader
                .read(&path, maximum)
                .map(PublicationFsResponse::Bytes)
                .map_err(|err| PublicationFsError::Io(format!("{err:?}"))),
        }
    }
}
