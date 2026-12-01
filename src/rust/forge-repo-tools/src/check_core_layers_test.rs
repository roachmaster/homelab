use super::*;
use crate::boot::memory::MemoryRepoFs;

#[test]
fn empty_core_dir_fails_as_vacuous_scan() {
    let fs = MemoryRepoFs::new();
    let err = check_core_layers(&fs, Path::new("/empty")).unwrap_err();
    assert!(err.to_string().contains("vacuous scan"), "got: {err}");
}
