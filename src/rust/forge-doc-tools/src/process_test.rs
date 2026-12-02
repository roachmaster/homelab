use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use std::collections::BTreeMap;

#[test]
fn translates_doc_process_request_over_memory_client() {
    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"rendered", b"");

    let req = DocProcRequest {
        program: "pandoc".into(),
        args: vec!["--version".into()],
        env_overrides: BTreeMap::from([("LC_ALL".into(), "C".into())]),
    };
    let resp = execute_with(&double, req).unwrap();
    assert_eq!(resp.exit_code, 0);
    assert_eq!(resp.stdout, "rendered");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].argv, vec!["pandoc", "--version"]);
    assert!(matches!(recorded[0].env, EnvPolicy::InheritWith(_)));
    assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
}
