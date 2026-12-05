//! SQLite fixture measurements used by branch unit and component tests.
use super::SqlitePresenceStore;
/// Inspect the actual connection that a presence heartbeat acquires. The write
/// pressure and the descriptor are confined to the fresh test fixture.
pub fn inspect_budget(store: &SqlitePresenceStore, path: &std::path::Path) -> (u32, bool, bool) {
    assert_eq!(path, store.path);
    let mut conn = store.connect().unwrap();
    let probe = conn.transaction().unwrap();
    let pages = probe
        .query_row("PRAGMA max_page_count", [], |r| r.get(0))
        .unwrap();
    probe
        .execute_batch("CREATE TABLE pressure(bytes BLOB)")
        .unwrap();
    let error = probe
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
