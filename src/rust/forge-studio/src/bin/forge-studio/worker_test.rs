//! Exercises the real worker poll with typed store receipts and stub artifacts.

use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;

type Reply = Result<StudioStoreResponse, StoreError>;

struct StoreTape(RefCell<VecDeque<(StudioStoreRequest, Reply)>>);

impl StoreTape {
    fn new(steps: impl IntoIterator<Item = (StudioStoreRequest, Reply)>) -> Self {
        Self(RefCell::new(steps.into_iter().collect()))
    }

    fn assert_drained(&self) {
        assert!(self.0.borrow().is_empty(), "unconsumed store requests");
    }
}

impl IoClient for StoreTape {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;

    fn execute(&self, request: StudioStoreRequest) -> Reply {
        let (expected, reply) = self
            .0
            .borrow_mut()
            .pop_front()
            .expect("unexpected store call");
        assert_eq!(request, expected);
        reply
    }
}

fn claim_fixture() -> (Catalog, BuildRow) {
    let revision = "b".repeat(40);
    let catalog = Catalog::load(&json!({"projects":[{
        "node":"test","project":"game","repository":"/owned/repo","revision":revision,"directory":"dist"
    }]})).unwrap();
    let project = catalog.projects.values().next().unwrap();
    let claim = BuildRow {
        build_id: "00000000-0000-4000-8000-000000000001".into(),
        node_alias: project.node.clone(),
        project_alias: project.project.clone(),
        revision,
        profile: PROFILE.into(),
        source_recipe: project.source_recipe(),
        intent_key: "fixture-intent".into(),
        state: "building".into(),
        attempts: 1,
        attempt_token: Some("fixture-lease".into()),
        artifact_digest: None,
        artifact_bytes: None,
        events: vec![],
    };
    (catalog, claim)
}

fn claimed(claim: &BuildRow) -> (StudioStoreRequest, Reply) {
    (
        StudioStoreRequest::Claim,
        Ok(StudioStoreResponse::Build(Some(claim.clone()))),
    )
}

fn finished(claim: &BuildRow, artifact: Option<(String, i64)>) -> (StudioStoreRequest, Reply) {
    (
        StudioStoreRequest::Finish {
            claim: Box::new(claim.clone()),
            artifact,
        },
        Ok(StudioStoreResponse::LeaseUpdated(true)),
    )
}

fn build(project: &Project, revision: &str) -> Result<Vec<u8>, String> {
    assert_eq!(project.repository, Path::new("/owned/repo"));
    assert_eq!(project.directory, "dist");
    assert_eq!(revision, "b".repeat(40));
    Ok(b"archive".to_vec())
}

#[test]
fn poll_publishes_only_after_renewal_and_passes_the_artifact_receipt_to_finish() {
    let (catalog, claim) = claim_fixture();
    let digest = artifact::sha256_hex(b"archive");
    let store = StoreTape::new([
        claimed(&claim),
        (
            StudioStoreRequest::Renew(Box::new(claim.clone())),
            Ok(StudioStoreResponse::LeaseUpdated(true)),
        ),
        finished(&claim, Some((digest.clone(), 7))),
    ]);
    let delay = poll(&store, &catalog, build, |archive| {
        assert_eq!(archive, b"archive");
        assert_eq!(
            store.0.borrow().len(),
            1,
            "renewal must precede publication"
        );
        Ok((digest, 7))
    });
    assert_eq!(delay, None);
    store.assert_drained();
}

#[test]
fn poll_leaves_recovered_work_to_its_current_owner_when_renewal_fails() {
    let (catalog, claim) = claim_fixture();
    for lease in [
        Ok(StudioStoreResponse::LeaseUpdated(false)),
        Err(StoreError::Db("fixture".into())),
    ] {
        let store = StoreTape::new([
            claimed(&claim),
            (StudioStoreRequest::Renew(Box::new(claim.clone())), lease),
        ]);
        assert_eq!(
            poll(&store, &catalog, build, |_| panic!(
                "publication without an active lease"
            )),
            None
        );
        store.assert_drained();
    }
}

#[test]
fn poll_finishes_without_an_artifact_on_invalid_source_or_failed_build() {
    let (catalog, claim) = claim_fixture();
    let mut wrong_source = claim.clone();
    wrong_source.source_recipe = "stale-recipe".into();
    for invalid in [
        wrong_source,
        BuildRow {
            node_alias: "absent".into(),
            ..claim.clone()
        },
    ] {
        let store = StoreTape::new([claimed(&invalid), finished(&invalid, None)]);
        assert_eq!(
            poll(
                &store,
                &catalog,
                |_, _| panic!("unapproved build"),
                |_| panic!("unapproved publish")
            ),
            None
        );
        store.assert_drained();
    }
    let store = StoreTape::new([claimed(&claim), finished(&claim, None)]);
    assert_eq!(
        poll(
            &store,
            &catalog,
            |_, _| Err("archive unavailable".into()),
            |_| panic!("failed build published")
        ),
        None
    );
    store.assert_drained();
}

#[test]
fn poll_marks_publish_failure_and_backs_off_when_no_claim_is_available() {
    let (catalog, claim) = claim_fixture();
    let store = StoreTape::new([
        claimed(&claim),
        (
            StudioStoreRequest::Renew(Box::new(claim.clone())),
            Ok(StudioStoreResponse::LeaseUpdated(true)),
        ),
        finished(&claim, None),
    ]);
    assert_eq!(
        poll(&store, &catalog, build, |_| Err(
            "artifact store unavailable".into()
        )),
        None
    );
    store.assert_drained();
    for (result, delay) in [
        (Ok(StudioStoreResponse::Build(None)), 1),
        (Err(StoreError::rejected(409, "conflict")), 1),
        (Err(StoreError::Db("temporary failure".into())), 2),
    ] {
        let store = StoreTape::new([(StudioStoreRequest::Claim, result)]);
        assert_eq!(
            poll(
                &store,
                &catalog,
                |_, _| panic!("missing claim"),
                |_| panic!("missing claim")
            ),
            Some(Duration::from_secs(delay))
        );
        store.assert_drained();
    }
}
