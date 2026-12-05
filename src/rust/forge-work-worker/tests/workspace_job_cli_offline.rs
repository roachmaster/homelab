use std::process::Command;

#[test]
fn forge_workspace_job_cli_fails_closed_without_frozen_grant() {
    let bin = env!("CARGO_BIN_EXE_forge-workspace-job");
    // Without /run/forge-job/order.json and required env vars, main() runs & exits non-zero
    // Note: never pass --await-grant in tests because freeze_grant sleeps in a wait loop.
    for args in [vec![], vec!["extra-arg"]] {
        let out = Command::new(bin).args(&args).output().unwrap();
        assert!(!out.status.success());
    }
}
