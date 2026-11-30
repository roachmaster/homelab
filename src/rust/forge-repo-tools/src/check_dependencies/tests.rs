use super::*;
use crate::boot::memory::MemoryRepoProcess;

#[test]
fn empty_packages_fail_as_vacuous_scan() {
    let proc = MemoryRepoProcess::default();
    proc.push_response(0, br#"{"packages":[]}"#, b"");
    let err = check_dependencies(&proc, Path::new("/empty")).unwrap_err();
    assert!(err.to_string().contains("vacuous scan"), "got: {err}");
}
