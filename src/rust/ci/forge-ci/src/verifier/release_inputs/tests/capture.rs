//! The installed command order and portal output boundary on success and refusal.
use super::super::capture::build;
use serde_json::json;
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path};
#[test]
fn role_failure_stops_before_portal_and_only_the_ui_log_can_select_assets() {
    let log = std::env::temp_dir().join(format!("forge-role-build-{}", uuid::Uuid::new_v4()));
    let toolchain = Path::new("/opt/forge-ci/toolchain");
    for mode in ["role-fails", "ui-duplicates", "success"] {
        fs::write(&log, "ASSETS /from-another-stage\n").unwrap();
        fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
        let mut observed = vec![];
        let mut stages = vec![];
        let result = build(false, toolchain, &log, &mut stages, |index, argv| {
            observed.push(argv);
            if index == 0 && mode == "role-fails" {
                return Ok(1);
            }
            if index == 5 {
                let mut out = fs::OpenOptions::new().append(true).open(&log).unwrap();
                writeln!(out, "ASSETS /target/ui-assets/candidate/assets").unwrap();
                if mode == "ui-duplicates" {
                    writeln!(out, "ASSETS /second").unwrap();
                }
            }
            Ok(0)
        });
        let expected = [
            "forge-mcp-db",
            "forge-agent",
            "forge-ci-service",
            "forge-pg-proxy",
        ];
        for (argv, binary) in observed.iter().zip(expected) {
            assert_eq!(argv[0], "/opt/forge-ci/toolchain/bin/cargo");
            assert_eq!(
                argv.windows(2)
                    .filter(|w| w[0] == "--bin")
                    .map(|w| w[1].as_str())
                    .collect::<Vec<_>>(),
                [binary]
            );
        }
        let mcp = &observed[0];
        assert!(mcp.windows(2).any(|w| w == ["-p", "forge-mcp"]));
        assert!(mcp.windows(2).any(|w| w == ["--features", "db"]));
        if mode == "role-fails" {
            assert!(result.is_err());
            assert_eq!(observed.len(), 1);
            assert_eq!(stages[0]["status"], "failed");
        } else if mode == "success" {
            let built = result.unwrap();
            assert_eq!(
                built.assets,
                Path::new("/target/ui-assets/candidate/assets")
            );
            assert_eq!(built.portal_commands.len(), 2);
            assert_eq!(built.portal_commands[0]["argv"], json!(observed[4]));
            assert_eq!(
                built.portal_commands[1]["argv"],
                json!(["/usr/bin/make", "release-assets"])
            );
        } else {
            assert!(matches!(result,Err(reason) if reason=="artifact_assets_not_exact"));
        }
    }
    fs::remove_file(log).unwrap();
}

#[test]
fn peer_command_witness_records_successful_invocations_and_stops_on_a_failed_wasm_pass() {
    let log = std::env::temp_dir().join(format!("forge-peer-build-{}", uuid::Uuid::new_v4()));
    let toolchain = Path::new("/opt/forge-ci/toolchain");
    for fail_second in [false, true] {
        fs::write(&log, b"").unwrap();
        fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
        let mut stages = Vec::new();
        let mut actual = Vec::new();
        let result = build(true, toolchain, &log, &mut stages, |_, argv| {
            let is_second = argv.iter().any(|arg| arg.ends_with("/release-wasm-b"));
            if argv.last().is_some_and(|arg| arg == "--prebuilt") {
                writeln!(
                    fs::OpenOptions::new().append(true).open(&log).unwrap(),
                    "ASSETS /target/ui-assets/candidate/assets"
                )
                .unwrap();
            }
            actual.push(json!({"argv":argv,"returncode":0}));
            Ok(if fail_second && is_second { 1 } else { 0 })
        });
        if fail_second {
            assert!(result.is_err());
            assert_eq!(stages.last().unwrap()["name"], "release_build_wasm-b");
            assert_eq!(stages.last().unwrap()["status"], "failed");
        } else {
            assert_eq!(actual.len(), 10);
            assert_eq!(actual, result.unwrap().portal_commands);
            assert_eq!(
                actual,
                forge_ci_common::release_inputs::peer_command_witness()
            );
            assert_eq!(
                actual.last().unwrap()["argv"][3],
                "src/rust/authoring/Cargo.toml"
            );
        }
    }
    fs::remove_file(log).unwrap();
}
