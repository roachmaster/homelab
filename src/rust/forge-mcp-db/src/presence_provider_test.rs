use super::*;

#[test]
fn subject_and_agent_patterns() {
    assert!(is_subject("static:0123456789ab"));
    assert!(is_subject("oauth:hmcpc_0123456789abcdef"));
    assert!(!is_subject("static:xyz"));
    assert!(is_agent_id("claude-1"));
    assert!(!is_agent_id("Claude"));
    assert!(!is_agent_id(""));
}
struct PrivatePresence(std::path::PathBuf);

impl PrivatePresence {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!(
            "forge-presence-fixture-{}",
            crate::util::token_hex(16)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    fn token(&self) -> std::path::PathBuf {
        self.0.join("reader.token")
    }

    fn store(&self) -> std::path::PathBuf {
        self.0.join("presence.sqlite3")
    }

    fn config(&self) -> PresenceConfig {
        let mut config = PresenceConfig {
            enabled: true,
            store_path: self.store().to_str().unwrap().into(),
            reader_token_file: self.token().to_str().unwrap().into(),
            ..Default::default()
        };
        config.subjects.insert(
            "static:bbbbbbbbbbbb".into(),
            PresenceIdentity {
                agent_id: "reviewer".into(),
                label: "Reviewer".into(),
            },
        );
        config.subjects.insert(
            "oauth:hmcpc_0123456789abcdef".into(),
            PresenceIdentity {
                agent_id: "author".into(),
                label: "Author".into(),
            },
        );
        config
    }

    fn write_private(&self, path: &std::path::Path, contents: &[u8]) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.write_all(contents).unwrap();
    }
}

impl Drop for PrivatePresence {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const READER: &str = "fixture_reader-with_private_credential";

fn principal(subject: &str, scopes: &[&str]) -> Principal {
    Principal {
        token_id: "fixture".into(),
        name: "Fixture".into(),
        subject: Some(subject.into()),
        scopes: scopes.iter().map(|scope| (*scope).into()).collect(),
    }
}

#[test]
fn heartbeat_records_only_authenticated_mapped_identity_and_freshness_is_bounded() {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
    let fixture = PrivatePresence::new();
    fixture.write_private(&fixture.token(), format!("{READER}\n").as_bytes());
    let mut presence = create_provider(&fixture.config()).unwrap().unwrap();
    let now = Arc::new(AtomicI64::new(10_000));
    let clock = now.clone();
    presence.clock = Box::new(move || clock.load(Ordering::SeqCst) as f64);
    assert_eq!(
        presence.snapshot().unwrap(),
        json!({"version":1,"agents":[
            {"agent_id":"author","label":"Author","state":"never","last_seen_at":null},
            {"agent_id":"reviewer","label":"Reviewer","state":"never","last_seen_at":null},
        ]})
    );
    for rejected in [
        principal("static:aaaaaaaaaaaa", &["read"]),
        principal("static:bbbbbbbbbbbb", &[]),
    ] {
        assert!(presence.heartbeat(&rejected).is_err());
        assert!(presence.store.last_seen().unwrap().is_empty());
    }
    let actor = principal("static:bbbbbbbbbbbb", &["read"]);
    let reply = presence.heartbeat(&actor).unwrap();
    assert_eq!(reply["agent_id"], "reviewer");
    assert_eq!(reply["state"], "online");
    assert_eq!(reply["freshness_seconds"], FRESH_SECONDS);
    assert_eq!(reply["heartbeat_interval_seconds"], HEARTBEAT_SECONDS);
    assert_eq!(presence.heartbeat(&actor).unwrap(), reply);
    for (second, state) in [(10_180, "online"), (10_181, "stale"), (9_999, "stale")] {
        now.store(second, Ordering::SeqCst);
        assert_eq!(presence.snapshot().unwrap()["agents"][1]["state"], state);
    }
    now.store(-1, Ordering::SeqCst);
    assert_eq!(
        presence.heartbeat(&actor).unwrap_err().0,
        "presence server time is unavailable"
    );
    assert_eq!(presence.store.last_seen().unwrap()["reviewer"], 10_000);
}

#[test]
fn reloading_declared_identities_prunes_retired_rows_and_preserves_retained_ones() {
    let fixture = PrivatePresence::new();
    fixture.write_private(&fixture.token(), READER.as_bytes());
    let mut config = fixture.config();
    let store = create_provider(&config).unwrap().unwrap().store;
    store.heartbeat("author", 100).unwrap();
    store.heartbeat("reviewer", 200).unwrap();
    drop(store);
    config.subjects.remove("oauth:hmcpc_0123456789abcdef");
    let store = create_provider(&config).unwrap().unwrap().store;
    assert_eq!(
        store.last_seen().unwrap(),
        [("reviewer".into(), 200)].into()
    );
    assert_eq!(
        store.heartbeat("author", 300).unwrap_err().0,
        "heartbeat identity is not configured"
    );
    drop(store);
    config.subjects.clear();
    assert!(create_provider(&config)
        .unwrap()
        .unwrap()
        .store
        .last_seen()
        .unwrap()
        .is_empty());
    config.enabled = false;
    std::fs::remove_file(fixture.token()).unwrap();
    assert!(create_provider(&config).unwrap().is_none());
}

#[test]
fn private_reader_and_database_refuse_foreign_layout_and_unsafe_paths() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let fixture = PrivatePresence::new();
    let token = fixture.token();
    fixture.write_private(&token, READER.as_bytes());
    let auth = ReaderTokenAuth::new(token.to_str().unwrap()).unwrap();
    let header = ("Authorization".into(), format!("Bearer {READER}"));
    assert!(auth.authenticate(std::slice::from_ref(&header)));
    assert!(!auth.authenticate(&[header.clone(), header]));
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(ReaderTokenAuth::new(token.to_str().unwrap()).is_err());
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let linked = fixture.0.join("reader-link");
    symlink(&token, &linked).unwrap();
    assert!(ReaderTokenAuth::new(linked.to_str().unwrap()).is_err());
    fixture.write_private(&token, b"bad token");
    assert!(ReaderTokenAuth::new(token.to_str().unwrap()).is_err());

    let db = fixture.store();
    fixture.write_private(&db, b"");
    let sqlite = rusqlite::Connection::open(&db).unwrap();
    sqlite.execute_batch("CREATE TABLE unrelated(x);").unwrap();
    assert!(
        matches!(SqlitePresenceStore::new(db.to_str().unwrap(), BTreeSet::new()),
        Err(PresenceError(detail)) if detail == "presence store has an unsupported schema")
    );
    sqlite
        .execute_batch("DROP TABLE unrelated; PRAGMA user_version=2;")
        .unwrap();
    assert!(
        matches!(SqlitePresenceStore::new(db.to_str().unwrap(), BTreeSet::new()),
        Err(PresenceError(detail)) if detail == "presence store has an unsupported schema")
    );
    sqlite
        .execute_batch(
            "PRAGMA user_version=0; CREATE TABLE agent_presence(agent_id TEXT, other INTEGER);",
        )
        .unwrap();
    assert!(
        matches!(SqlitePresenceStore::new(db.to_str().unwrap(), BTreeSet::new()),
        Err(PresenceError(detail)) if detail == "presence store has unexpected columns")
    );
}

#[test]
fn observed_rows_are_validated_against_the_frozen_agent_set() {
    let fixture = PrivatePresence::new();
    let path = fixture.store();
    let store =
        SqlitePresenceStore::new(path.to_str().unwrap(), ["reviewer".to_string()].into()).unwrap();
    let sqlite = rusqlite::Connection::open(path).unwrap();
    sqlite
        .execute_batch("INSERT INTO agent_presence VALUES ('retired', 100);")
        .unwrap();
    assert_eq!(
        store.last_seen().unwrap_err().0,
        "presence store contains invalid timestamps or identities"
    );
    sqlite.execute_batch("DELETE FROM agent_presence; INSERT INTO agent_presence VALUES ('reviewer', 253402300800);").unwrap();
    assert_eq!(
        store.last_seen().unwrap_err().0,
        "presence store contains invalid timestamps or identities"
    );
}

#[test]
fn each_presence_connection_bounds_pages_bytes_and_private_file_identity() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let fixture = PrivatePresence::new();
    let path = fixture.store();
    fixture.write_private(&path, b"");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA page_size=8192; VACUUM;").unwrap();
    drop(db);
    let ids: BTreeSet<String> = (0..16).map(|i| format!("agent-{i}")).collect();
    let mut excess = ids.clone();
    excess.insert("seventeenth".into());
    assert!(SqlitePresenceStore::new(path.to_str().unwrap(), excess).is_err());
    let store = SqlitePresenceStore::new(path.to_str().unwrap(), ids.clone()).unwrap();
    for id in &ids {
        store.heartbeat(id, 60).unwrap();
    }
    assert!(store.heartbeat("seventeenth", 120).is_err());
    assert_eq!(store.last_seen().unwrap().len(), 16);
    let (pages, bounded, cloexec) = inspect_budget(&store, &path);
    assert_eq!(pages, 128);
    assert!(bounded);
    if cfg!(target_os = "linux") {
        assert!(cloexec);
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.heartbeat("agent-0", 120).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let original = path.with_extension("original");
    std::fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(store.heartbeat("agent-0", 120).is_err());
    let saved = rusqlite::Connection::open(&original).unwrap();
    assert_eq!(
        saved
            .query_row(
                "SELECT last_seen FROM agent_presence WHERE agent_id='agent-0'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        60
    );
}

/// Inspect the actual connection that a presence heartbeat acquires. The write
/// pressure and the descriptor are confined to the fresh test fixture.
pub(crate) fn inspect_budget(
    store: &SqlitePresenceStore,
    path: &std::path::Path,
) -> (u32, bool, bool) {
    let conn = store.connect().unwrap();
    let pages = conn
        .query_row("PRAGMA max_page_count", [], |r| r.get(0))
        .unwrap();
    conn.execute_batch("CREATE TABLE pressure(bytes BLOB)")
        .unwrap();
    let error = conn
        .execute("INSERT INTO pressure VALUES(zeroblob(1048576))", [])
        .unwrap_err();
    let bounded = error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
        && std::fs::metadata(path).unwrap().len() <= 1024 * 1024;
    #[cfg(target_os = "linux")]
    let closed_on_exec = {
        let flags: Vec<_> = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter(|f| std::fs::read_link(f.path()).ok().as_deref() == Some(path))
            .map(|f| {
                let info = std::fs::read_to_string(
                    std::path::Path::new("/proc/self/fdinfo").join(f.file_name()),
                )
                .unwrap();
                let flags = info
                    .lines()
                    .find_map(|line| line.strip_prefix("flags:"))
                    .unwrap();
                u32::from_str_radix(flags.trim(), 8).unwrap()
            })
            .collect();
        flags.len() >= 2 && flags.iter().all(|v| v & nix::libc::O_CLOEXEC as u32 != 0)
    };
    #[cfg(not(target_os = "linux"))]
    let closed_on_exec = false;
    (pages, bounded, closed_on_exec)
}

#[test]
fn writable_ancestor_and_replaced_regular_file_refuse_presence() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let fixture = PrivatePresence::new();
    let inner = fixture.0.join("inner");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inner)
        .unwrap();
    let path = inner.join("presence.db");
    let ids: BTreeSet<String> = ["reviewer".to_string()].into();
    std::fs::set_permissions(&fixture.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(SqlitePresenceStore::new(path.to_str().unwrap(), ids.clone()).is_err());
    assert!(!path.exists());
    std::fs::set_permissions(&fixture.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = SqlitePresenceStore::new(path.to_str().unwrap(), ids).unwrap();
    store.heartbeat("reviewer", 100).unwrap();
    let original = path.with_extension("old");
    std::fs::rename(&path, &original).unwrap();
    std::fs::copy(&original, &path).unwrap();
    assert!(store.heartbeat("reviewer", 120).is_err());
    std::fs::rename(original, &path).unwrap();
    assert_eq!(store.last_seen().unwrap()["reviewer"], 100);
}
