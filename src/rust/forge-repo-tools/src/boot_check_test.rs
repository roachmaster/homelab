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
                assert!(path.ends_with("Cargo.toml") || path.ends_with("src/boot/mod.rs"));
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

struct SubCompartmentInventory {
    extra_nested_boot: Option<(&'static str, &'static str)>,
}

impl IoClient for SubCompartmentInventory {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: RepoFsRequest) -> Result<RepoFsResponse, RepoToolError> {
        let all_expected: Vec<&str> = UNIT_PACKAGES
            .iter()
            .chain(EXTERNAL_BOOT_PACKAGES)
            .copied()
            .collect();
        let (nested_kernel, top_level) = all_expected.split_at(all_expected.len() / 2);
        match request {
            RepoFsRequest::ListDir(dir) if dir == Path::new("/workspace") => {
                let mut entries: Vec<String> =
                    top_level.iter().map(|s| (*s).to_owned()).collect();
                entries.extend([
                    "Cargo.toml".into(),
                    "target".into(),
                    "kernel".into(),
                    "portal".into(),
                    "forge-no-manifest".into(),
                ]);
                Ok(RepoFsResponse::Entries(entries))
            }
            RepoFsRequest::ListDir(dir) if dir == Path::new("/workspace/kernel") => {
                let mut entries: Vec<String> =
                    nested_kernel.iter().map(|s| (*s).to_owned()).collect();
                if let Some(("kernel", extra)) = self.extra_nested_boot {
                    entries.push(extra.to_owned());
                }
                Ok(RepoFsResponse::Entries(entries))
            }
            RepoFsRequest::ListDir(dir) if dir == Path::new("/workspace/portal") => {
                Ok(RepoFsResponse::Entries(vec![".gitkeep".into()]))
            }
            RepoFsRequest::IsDir(path) => Ok(RepoFsResponse::Bool(
                path == Path::new("/workspace/kernel") || path == Path::new("/workspace/portal"),
            )),
            RepoFsRequest::IsFile(path) => {
                if path == Path::new("/workspace/forge-no-manifest/Cargo.toml") {
                    return Ok(RepoFsResponse::Bool(false));
                }
                Ok(RepoFsResponse::Bool(
                    path.ends_with("Cargo.toml") || path.ends_with("src/boot/mod.rs"),
                ))
            }
            request => panic!("unexpected filesystem request {request:?}"),
        }
    }
}

#[test]
fn verify_inventory_discovers_sub_compartment_crates_and_ignores_non_crates() {
    let ok_fs = SubCompartmentInventory {
        extra_nested_boot: None,
    };
    verify_inventory(&ok_fs, Path::new("/workspace")).unwrap();

    let extra_fs = SubCompartmentInventory {
        extra_nested_boot: Some(("kernel", "forge-nested-unregistered")),
    };
    let err = verify_inventory(&extra_fs, Path::new("/workspace")).unwrap_err();
    assert!(
        err.to_string().contains("forge-nested-unregistered"),
        "got: {err}"
    );
}
