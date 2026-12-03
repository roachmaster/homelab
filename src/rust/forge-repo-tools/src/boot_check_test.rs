//! Fail-closed checks for boot suite inventory, selection, and receipts.

use super::*;
use serde_json::json;

struct InventoryWithUnregisteredBoot;

impl IoClient for InventoryWithUnregisteredBoot {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: RepoFsRequest) -> Result<RepoFsResponse, RepoToolError> {
        match request {
            RepoFsRequest::ListDir(root) => {
                assert_eq!(root, Path::new("/workspace"));
                let entries = UNIT_PACKAGES
                    .iter()
                    .chain(EXTERNAL_BOOT_PACKAGES)
                    .copied()
                    .chain(["forge-unregistered"])
                    .map(str::to_owned)
                    .collect();
                Ok(RepoFsResponse::Entries(entries))
            }
            RepoFsRequest::IsFile(path) => {
                assert!(path.ends_with("src/boot/mod.rs"));
                Ok(RepoFsResponse::Bool(true))
            }
            request => panic!("unexpected filesystem request {request:?}"),
        }
    }
}

#[test]
fn an_unregistered_boot_module_fails_before_cargo_runs() {
    struct NoProcess;
    impl IoClient for NoProcess {
        type Request = RepoProcRequest;
        type Response = RepoProcResponse;
        type Error = RepoToolError;

        fn execute(&self, request: RepoProcRequest) -> Result<RepoProcResponse, RepoToolError> {
            panic!("unexpected subprocess {request:?}")
        }
    }

    let error = check_boot(
        &InventoryWithUnregisteredBoot,
        &NoProcess,
        Path::new("/workspace"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("forge-unregistered"));
}

fn sample() -> Suite {
    Suite {
        package: "forge-demo".into(),
        target: "forge_demo".into(),
        unit: true,
    }
}

#[test]
fn cargo_must_build_the_exact_declared_harness_once() {
    let suite = sample();
    let suites = std::slice::from_ref(&suite);
    let picked = json!({
        "reason": "compiler-artifact",
        "manifest_path": "/workspace/forge-demo/Cargo.toml",
        "executable": "/cache/tests/forge_demo",
        "target": {"name": "forge_demo", "kind": ["lib"]},
        "profile": {"test": true}
    });
    let mut dependency = picked.clone();
    dependency["profile"]["test"] = json!(false);
    assert!(test_artifacts(&dependency.to_string(), suites).is_err());
    let actual = test_artifacts(&format!("{dependency}\n{picked}"), suites).unwrap();
    assert_eq!(
        actual[&suite],
        (
            PathBuf::from("/cache/tests/forge_demo"),
            PathBuf::from("/workspace/forge-demo")
        )
    );
    assert!(test_artifacts(&format!("{picked}\n{picked}"), suites).is_err());
}

#[test]
fn a_green_harness_must_contain_the_bring_up_assertion() {
    let suite = sample();
    let make_response = |text: String| RepoProcResponse {
        exit_code: 0,
        stdout: text.into_bytes(),
        stderr: Vec::new(),
    };
    let summary = "test result: ok. 1 passed; 0 failed; 0 ignored;";
    assert!(record_test(&suite, make_response(summary.into())).is_err());
    let receipt = record_test(
        &suite,
        make_response(format!(
            "test boot::tests::{MEMORY_BRING_UP} ... ok\n{summary}"
        )),
    )
    .unwrap();
    assert_eq!(receipt.passed, 1);
    let request = test_request(&suite, Path::new("/cache/test"), Path::new("/workspace"));
    assert_eq!(request.args, ["boot::"]);
    assert_eq!(
        request.env_overrides["FORGE_DISABLE_DISPOSABLE_POSTGRES"],
        "1"
    );
    assert_eq!(
        request.env_overrides["FORGE_REQUIRE_DISPOSABLE_POSTGRES"],
        "0"
    );
}
