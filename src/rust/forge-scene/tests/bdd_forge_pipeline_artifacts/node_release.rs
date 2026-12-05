//! Admit through the installed release-stage route with the storage boundary observed.
use super::fixtures::{BINARY, MAIN};
use super::{dispatch_stage, smoke_receipt, World, ARTIFACT, RELEASE_DIR, SMOKE_RECEIPT};
use forge_clients::fs::{FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::canonical::sha256_hex;
use serde_json::Value;
use std::path::Path;

#[derive(Default)]
struct StageCases {
    valid: World,
    changed: World,
    missing: World,
}

#[test]
fn protected_build_stages_one_complete_version_and_rejects_invalid_inputs_before_writing() {
    let steps = Steps::<StageCases>::new()
        .given("forge-k8s can validate protected build digests and passing smoke evidence", |c,_| {
            for w in [&mut c.valid, &mut c.changed, &mut c.missing] {
                w.build.fs.0.seed_file(ARTIFACT, BINARY);
            }
            for w in [&mut c.valid, &mut c.changed] {
                w.build.fs.0.seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
            }
            c.changed.build.fs.0.seed_file(ARTIFACT, b"other release bytes");
            Ok(())
        })
        .when("runtime-release-stage runs for a verified runtime build output", |c,_| {
            for w in [&mut c.valid, &mut c.changed, &mut c.missing] { dispatch_stage(w)?; }
            Ok(())
        })
        .then("the binary and manifest are written atomically into a versioned node release directory", |c,_| {
            let fs = &c.valid.build.fs;
            let release = Path::new(RELEASE_DIR);
            let receipt = c.valid.report.as_ref().ok_or("missing stage result")?;
            let FsResponse::Bytes(record) = fs.execute(FsRequest::ReadRootOwnedFile {
                path:release.join("release.json"), max_bytes: 16 * 1024,
            }).map_err(|e| e.to_string())? else { return Err("missing protected manifest".into()); };
            ensure(serde_json::from_slice::<Value>(&record).ok().as_ref() == Some(receipt) && receipt["commit"] == MAIN &&
                   receipt["sha256"] == sha256_hex(BINARY), "installed manifest is not the acknowledged build identity")?;
            let FsResponse::Bytes(binary) = fs.execute(FsRequest::ReadRootOwnedExecutable {
                path:release.join("bin/forge-pg-proxy"),max_bytes:64,
            }).map_err(|e| e.to_string())? else { return Err("missing executable".into()); };
            ensure(binary == BINARY && fs.0.recorded_requests().iter().filter(|r| matches!(r,
                FsRequest::PublishDirectory { from, to } if from != to && to == release)).count() == 1,
                "expected both installed files and one atomic directory publication")
        })
        .then("incomplete or unverified build outputs are refused before touching the node release root", |c,_| {
            for (w, reason) in [(&c.changed,"checksum"),(&c.missing,"smoke")] {
                ensure(w.report.is_none() && w.validation_error.as_deref().is_some_and(|s|s.contains(reason)),
                    format!("unexpected admission of {reason} case: {:?}",w.validation_error))?;
                ensure(!w.build.fs.0.recorded_requests().iter().any(|r|matches!(r,FsRequest::CreateProtectedStaging{..}|FsRequest::PublishDirectory{..}|FsRequest::WriteBytes{..})),
                    "an invalid build caused a staging write")?;
            }
            Ok(())
        });
    let source = include_str!("../../features/forge_k8s_node_release_staging.feature");
    verify_scenarios(
        source,
        &steps,
        &["Protected build and smoke receipts stage an immutable node release directory"],
    )
    .unwrap();
}
