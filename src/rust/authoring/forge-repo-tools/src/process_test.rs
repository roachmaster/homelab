use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use std::path::PathBuf;

#[test]
fn translates_captured_and_inherited_requests_over_memory_client() {
    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"out\n", b"err\n");
    double.push_exit(2, b"", b"");

    let mut req = RepoProcRequest::captured("git", vec!["status".into()]);
    req.cwd = Some(PathBuf::from("/repo"));
    req.env_overrides.insert("GIT_PAGER".into(), "cat".into());

    let resp = execute_with(&double, req).unwrap();
    assert_eq!(resp.exit_code, 0);
    assert_eq!(resp.stdout, b"out\n");
    assert_eq!(resp.stderr, b"err\n");

    let mut inh = RepoProcRequest::captured("cargo", vec!["test".into()]);
    inh.inherit_stdio = true;
    let resp2 = execute_with(&double, inh).unwrap();
    assert_eq!(resp2.exit_code, 2);
    assert!(resp2.stdout.is_empty());

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].argv, vec!["git", "status"]);
    assert_eq!(recorded[0].cwd, Some(PathBuf::from("/repo")));
    assert!(matches!(recorded[0].env, EnvPolicy::InheritWith(_)));
    assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
    assert_eq!(recorded[1].stdin, StdinPolicy::Inherit);
    assert_eq!(recorded[1].stdio, StdioPolicy::Inherit);
}
