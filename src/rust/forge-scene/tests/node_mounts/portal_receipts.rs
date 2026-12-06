//! The installed portal volume layout and Linux permissions bound the service's filesystem authority.
use super::pod::Pod;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::canonical::sha256_hex;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const FEATURE: &str = include_str!("../../features/forge_edge_portal_ci_receipts.feature");
const CASE: &str = "Portal read access cannot forge or alter a protected CI receipt";

#[derive(Default)]
struct World {
    pod: Option<Pod>,
    receipt: PathBuf,
    digest: String,
    failures: Vec<String>,
}

#[test]
#[ignore = "requires offline Helm and Linux user/mount namespaces; make node-runtime-mount-test"]
fn installed_portal_has_no_writable_path_to_verifier_evidence() {
    let steps = Steps::<World>::new()
        .given("Protected CI receipts can restrict write permissions exclusively to the Forge CI verifier", |w,_| {
            let pod = Pod::portal();
            let conf: Value = serde_yaml_ng::from_str(include_str!("../../../../../src/resources/deploy/k8s/environments/mission-control/forge-ci-native.yaml")).unwrap();
            let results = Path::new(conf["native"]["results_root"].as_str().ok_or("missing verifier result location")?);
            let receipt = results.join("00000000-0000-4000-8000-000000000001.json");
            let host_path = pod.root.join("host").join(receipt.strip_prefix("/").map_err(|e|e.to_string())?);
            let dir = host_path.parent().unwrap();
            fs::create_dir_all(dir).map_err(|e|e.to_string())?;
            fs::set_permissions(dir,fs::Permissions::from_mode(0o750)).map_err(|e|e.to_string())?;
            let bytes = br#"{"status":"failed","cleanup_confirmed":true}"#;
            fs::write(&host_path,bytes).map_err(|e|e.to_string())?;
            fs::set_permissions(&host_path,fs::Permissions::from_mode(0o640)).map_err(|e|e.to_string())?;
            ensure(pod.spec["automountServiceAccountToken"]==false && pod.spec["hostPID"]!=true, "portal could access a host identity")?;
            for c in pod.init().iter().chain(pod.spec["containers"].as_array().ok_or("missing portal containers")?) {
                ensure(c["securityContext"]["privileged"]!=true && c["securityContext"]["readOnlyRootFilesystem"]==true, "unexpected filesystem privileges")?;
                for mount in c["volumeMounts"].as_array().ok_or("missing mounts")? {
                    let vol=pod.spec["volumes"].as_array().unwrap().iter().find(|v|v["name"]==mount["name"]).ok_or("unbound mount")?;
                    if let Some(source)=vol["hostPath"]["path"].as_str() {
                        ensure(mount["readOnly"]==true && !results.starts_with(source) && !Path::new(source).starts_with(results), "portal exposes verifier storage or writable host bytes")?;
                    }
                }
            }
            w.digest=sha256_hex(bytes);
            w.pod=Some(pod);
            w.receipt=receipt;
            Ok(())
        })
        .when("the portal service identity attempts to write or delete a receipt file", |w,_| {
            let pod=w.pod.as_ref().unwrap();
            let receipt=w.receipt.to_str().unwrap();
            // A successful sibling read distinguishes a working namespace from launcher failure.
            let canary="/opt/homelab-forge/replay-archive/canary.json";
            let host_canary=pod.root.join("host").join(canary.trim_start_matches('/'));
            fs::write(&host_canary,b"original").map_err(|e|e.to_string())?;
            let read=pod.run(pod.role(),Some(&["/usr/bin/cat",canary]))?;
            ensure(read.status.success() && read.stdout==b"original","portal did not reach its declared read-only archive")?;
            for target in [receipt,canary] {
                for argv in [vec!["/usr/bin/truncate","-s","0",target],vec!["/usr/bin/unlink",target]] {
                    let obs=pod.run(pod.role(),Some(&argv))?;
                    ensure(!obs.status.success(),"portal mutated evidence")?;
                    w.failures.push(String::from_utf8_lossy(&obs.stderr).into_owned());
                }
            }
            ensure(fs::read(host_canary).is_ok_and(|b|b==b"original"),"alternate mount changed")?;
            Ok(())
        })
        .then("storage access denies the mutation and existing verification evidence stays intact", |w,_| {
            let host=w.pod.as_ref().unwrap().root.join("host").join(w.receipt.strip_prefix("/").unwrap());
            ensure(w.failures.len()==4 && w.failures[..2].iter().all(|s|s.contains("No such file or directory")) &&
                w.failures[2..].iter().all(|s|s.contains("Read-only file system")) && fs::read(host).is_ok_and(|b|sha256_hex(&b)==w.digest),
                &format!("unexpected portal filesystem outcome {:?}",w.failures))
        });
    assert_eq!(
        verify_scenarios(FEATURE, &steps, &[CASE])
            .unwrap()
            .scenarios,
        1
    );
}
