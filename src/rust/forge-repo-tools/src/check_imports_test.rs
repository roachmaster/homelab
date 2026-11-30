use super::*;
use crate::boot::memory::MemoryRepoFs;

#[test]
fn empty_workspace_fails_as_vacuous_scan() {
    let fs = MemoryRepoFs::new();
    let err = check_workspace_imports(&fs, Path::new("/empty")).unwrap_err();
    assert!(err.to_string().contains("vacuous scan"), "got: {err}");
}
