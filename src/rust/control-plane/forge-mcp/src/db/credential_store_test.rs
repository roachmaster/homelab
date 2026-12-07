//! Credential issuance, rotation, and handoff over an owned private store.

use super::*;
use crate::db::auth::BearerTokenAuth;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "forge-mcp-credential-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }

    fn store(&self) -> CredentialStore {
        let group = nix::unistd::Group::from_gid(nix::unistd::getegid())
            .unwrap()
            .map(|group| group.name)
            .unwrap_or_default();
        CredentialStore::new(self.0.join("tokens.json"), group)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn use_token(auth: &BearerTokenAuth, token: &str) -> bool {
    auth.authenticate(&[("Authorization".into(), format!("Bearer {token}"))])
        .is_some_and(|principal| principal.has_scope("read"))
}

#[test]
fn issued_credentials_rotate_with_overlap_then_revoke_durably() {
    let fixture = Fixture::new();
    let store = fixture.store();
    assert!(store.list().unwrap().is_empty());
    let credential_path = fixture.0.join("initial.handoff");
    let (issued, first) = store
        .create(
            "Fixture reader".into(),
            5,
            vec!["read".into(), "read".into()],
            |id, token| {
                assert!(is_token_id(id));
                Ok((store.handoff(&credential_path, token)?, token.to_owned()))
            },
        )
        .unwrap();
    let id = issued["id"].as_str().unwrap();
    assert_eq!(issued["scopes"], json!(["read"]));
    assert_eq!(issued["status"], "active");
    assert_eq!(
        store.list().unwrap().as_slice(),
        std::slice::from_ref(&issued)
    );
    assert_eq!(
        credential_path.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(std::fs::read_to_string(&credential_path).unwrap().trim() == first);
    assert_eq!(
        store.path.metadata().unwrap().permissions().mode() & 0o777,
        0o640
    );

    let auth = BearerTokenAuth::new(store.path.clone());
    assert!(use_token(&auth, &first));
    let original = std::fs::read(&store.path).unwrap();
    assert!(!original
        .windows(first.len())
        .any(|bytes| bytes == first.as_bytes()));
    let (initial, _) = read_store(&store.path, true).unwrap();
    let first_salt = initial["tokens"][0]["salt"].as_str().unwrap();
    assert_eq!(
        initial["tokens"][0]["sha256"],
        salted_token_hash(first_salt, &first)
    );

    assert_eq!(
        store
            .rotate::<()>(id, 5, 2, |_| Err(StoreError::Storage))
            .unwrap_err(),
        StoreError::Storage
    );
    assert_eq!(std::fs::read(&store.path).unwrap(), original);
    let (rotated, second) = store
        .rotate(id, 5, 2, |token| Ok((None, token.to_owned())))
        .unwrap();
    let rotation_id = rotated["rotation_id"].as_str().unwrap();
    assert!(!rotated["overlap_until"].is_null());
    assert!(!crate::db::util::constant_time_eq(
        first.as_bytes(),
        second.as_bytes()
    ));
    assert!(use_token(&auth, &first));
    assert!(use_token(&auth, &second));
    let (saved, _) = read_store(&store.path, true).unwrap();
    let current = &saved["tokens"][0];
    assert_eq!(current["previous"]["salt"], first_salt);
    assert_ne!(current["salt"], first_salt);
    assert_eq!(
        current["sha256"],
        salted_token_hash(current["salt"].as_str().unwrap(), &second)
    );
    assert_eq!(
        store
            .rotate::<()>(id, 5, 2, |_| panic!(
                "active rotation must stop before delivery"
            ))
            .unwrap_err(),
        StoreError::Conflict("a rotation is still active")
    );
    assert_eq!(
        store.finish(id, "different-rotation"),
        Err(StoreError::Conflict(
            "rotation id does not match the most recent rotation"
        ))
    );
    assert!(store.finish(id, rotation_id).unwrap());
    assert!(!store.finish(id, rotation_id).unwrap());
    assert!(!use_token(&auth, &first));
    assert!(use_token(&auth, &second));

    let (revoked, changed) = store.revoke(id).unwrap();
    assert!(changed);
    assert_eq!(revoked["status"], "revoked");
    assert!(!store.revoke(id).unwrap().1);
    assert!(!use_token(&auth, &second));
    assert_eq!(
        store
            .rotate::<()>(id, 5, 0, |_| panic!(
                "revoked token must stop before delivery"
            ))
            .unwrap_err(),
        StoreError::Conflict("revoked credential cannot be rotated")
    );
}

#[test]
fn invalid_issuance_and_failed_handoff_leave_no_new_credential() {
    let fixture = Fixture::new();
    let store = fixture.store();
    for (name, ttl, scopes, expected) in [
        (" invalid", 5, vec![], "name"),
        ("valid", 0, vec![], "ttl_days"),
        (
            "valid",
            5,
            vec!["unknown".into()],
            "unknown credential scope",
        ),
    ] {
        let error = store
            .create::<()>(name.into(), ttl, scopes, |_, _| {
                panic!("invalid inputs must stop before delivery")
            })
            .unwrap_err();
        assert!(matches!(error, StoreError::Invalid(message) if message.starts_with(expected)));
    }
    assert!(!store.path.exists());
    let handoff_path = fixture.0.join("undurable.handoff");
    let handoff = store.handoff(&handoff_path, "fixture-only").unwrap();
    assert!(handoff_path.is_file());
    assert_eq!(
        store.save_issued(&json!({}), handoff),
        Err(StoreError::Storage)
    );
    assert!(!handoff_path.exists());
    assert!(!store.path.exists());

    assert!(matches!(
        store.handoff(&store.path, "fixture-only"),
        Err(StoreError::Invalid(
            "handoff file must differ from the verifier store"
        ))
    ));
    let shared = fixture.0.join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        store.handoff(&shared.join("token"), "fixture-only"),
        Err(StoreError::Invalid(
            "handoff directory must be owned by the operator and protected from other writers"
        ))
    ));
    assert!(!shared.join("token").exists());
    assert!(store.list().unwrap().is_empty());
}
