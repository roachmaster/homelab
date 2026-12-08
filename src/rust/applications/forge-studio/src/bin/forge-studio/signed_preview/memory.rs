//! Scenario-owned Studio store and artifact ports. Every port call is recorded.
use forge_core::io_client::IoClient;
use forge_studio::artifact::sha256_hex;
use forge_studio::boot::{
    memory::MemoryStudioArtifacts, BootError, StudioArtifactRequest, StudioArtifactResponse,
    StudioStoreRequest, StudioStoreResponse,
};
use forge_studio::store::{BuildRow, EventRow, StoreError};
use std::{cell::RefCell, rc::Rc};

const ID: &str = "00000000-0000-4000-8000-000000000001";

#[derive(Default, Clone)]
pub(super) struct Store {
    row: Rc<RefCell<Option<BuildRow>>>,
    pub(super) calls: Rc<RefCell<Vec<StudioStoreRequest>>>,
}
impl IoClient for Store {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.borrow_mut().push(request.clone());
        let mut row = self.row.borrow_mut();
        match request {
            StudioStoreRequest::Submit {
                project,
                revision,
                profile,
                intent,
                source_recipe,
                approved_revision,
                ..
            } if row.is_none() && revision == approved_revision => {
                *row = Some(BuildRow {
                    build_id: ID.into(),
                    node_alias: project.0,
                    project_alias: project.1,
                    revision,
                    profile,
                    source_recipe,
                    intent_key: intent,
                    state: "queued".into(),
                    attempts: 0,
                    attempt_token: None,
                    artifact_digest: None,
                    artifact_bytes: None,
                    events: vec![EventRow {
                        sequence: 1,
                        state: "queued".into(),
                    }],
                });
            }
            StudioStoreRequest::Claim if row.as_ref().is_some_and(|b| b.state == "queued") => {
                let b = row.as_mut().unwrap();
                b.state = "running".into();
                b.attempts += 1;
                b.attempt_token = Some("fixture-lease".into());
                b.events.push(EventRow {
                    sequence: 2,
                    state: b.state.clone(),
                });
            }
            StudioStoreRequest::Renew(claim) => {
                return Ok(StudioStoreResponse::LeaseUpdated(
                    row.as_ref() == Some(&claim),
                ))
            }
            StudioStoreRequest::Finish {
                claim,
                artifact: Some((digest, size)),
            } if row.as_ref() == Some(&claim) => {
                let b = row.as_mut().unwrap();
                b.state = "succeeded".into();
                b.artifact_digest = Some(digest);
                b.artifact_bytes = Some(size);
                b.events.push(EventRow {
                    sequence: 3,
                    state: b.state.clone(),
                });
                return Ok(StudioStoreResponse::LeaseUpdated(true));
            }
            StudioStoreRequest::Status {
                node_alias,
                project_alias,
                build_id,
                ..
            } if row.as_ref().is_some_and(|b| {
                b.build_id == build_id
                    && b.node_alias == node_alias
                    && b.project_alias == project_alias
            }) => {}
            _ => return Err(StoreError::rejected(409, "unexpected_store_operation")),
        }
        Ok(StudioStoreResponse::Build(row.clone()))
    }
}

#[derive(Default, Clone)]
pub(super) struct Artifacts {
    memory: MemoryStudioArtifacts,
    pub(super) published: Rc<RefCell<Vec<u8>>>,
    // Amount delivered by each actual read, including attempts for missing digests.
    pub(super) reads: Rc<RefCell<Vec<(String, usize)>>>,
}
impl Artifacts {
    pub(super) fn publish(&self, bytes: &[u8]) -> Result<(String, i64), String> {
        let digest = sha256_hex(bytes);
        self.memory.seed(&digest, "preview.zip", bytes);
        self.published.borrow_mut().extend_from_slice(bytes);
        Ok((digest, i64::try_from(bytes.len()).unwrap()))
    }
}
impl IoClient for Artifacts {
    type Request = StudioArtifactRequest;
    type Response = StudioArtifactResponse;
    type Error = BootError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let result = self.memory.execute(request.clone());
        if let StudioArtifactRequest::ReadPreviewFile { build_id, .. } = request {
            let len = match &result {
                Ok(StudioArtifactResponse::Bytes(b)) => b.len(),
                _ => 0,
            };
            self.reads.borrow_mut().push((build_id, len));
        }
        result
    }
}
