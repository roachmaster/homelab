//! Real Helm render and unprivileged Linux mount component for the node-to-emptyDir route.
#[path = "node_mounts/pod.rs"]
mod pod;
#[path = "node_mounts/portal_receipts.rs"]
mod portal_receipts;

use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::canonical::sha256_hex;
use pod::{Observation, Pod};
use serde_json::{json, Value};
use std::fs;

const FEATURE: &str = include_str!("../features/forge_k8s_node_release_staging.feature");
const TITLES: &[&str] = &[
    "Init container copies and verifies the staged binary into pod emptyDir",
    "Digest mismatch in init container fails pod startup closed",
    "Runtime containers cannot mutate the hostPath release directory",
];

#[derive(Default)]
struct World {
    pod: Pod,
    boots: Vec<Vec<Observation>>,
    refusals: Vec<String>,
}

fn check_volumes(w: &World) -> Result<(), String> {
    let vols = w.pod.spec["volumes"].as_array().unwrap();
    let volume = |name| vols.iter().find(|v| v["name"] == name);
    let release = volume("release").ok_or("no release volume")?;
    ensure(
        release["hostPath"]["type"] == "File"
            && release["hostPath"]["path"].as_str().is_some_and(|p| {
                p.starts_with("/opt/homelab-forge/releases/forge-runtime-")
                    && p.ends_with("/bin/forge-pg-proxy")
            }),
        "role source is not the released node binary",
    )?;
    ensure(
        volume("runtime").is_some_and(|v| v["emptyDir"] == json!({}))
            && volume("declaration").is_some_and(|v| v["configMap"]["name"] == "forge-pg-proxy"),
        "runtime or checksum source changed",
    )
}

fn names(boot: &[Observation]) -> Vec<&str> {
    boot.iter().map(|r| r.name.as_str()).collect()
}
fn output(o: &Observation) -> String {
    String::from_utf8_lossy(&o.result.stderr).into_owned()
}

#[test]
#[ignore = "requires Helm, bubblewrap and unprivileged Linux user/mount namespaces"]
fn rendered_node_release_launch_and_corruption_refusal() {
    let steps=Steps::<World>::new()
        .given("a K3s runtime pod can mount the node release directory as a read-only hostPath volume",|w,_|check_volumes(w))
        .when("the pod starts its init container for a declared FORGE_ROLE",|w,_|{w.boots.push(w.pod.start()?); Ok(())})
        .then("the init container copies the binary into pod-local emptyDir and verifies its SHA-256 digest",|w,_|{
            let boot=&w.boots[0];
            ensure(names(boot)==["stage-main-release","verify-main-release","prepare-role-configuration","forge"] &&
                boot.iter().all(|r|r.result.status.success()),format!("boot: {:?}", boot.iter().map(|o|(&o.name,output(o))).collect::<Vec<_>>()))?;
            ensure(boot[1].result.stdout==b"/opt/forge/runtime/pg-proxy: OK\n" &&
                fs::read(w.pod.root.join("runtime/pg-proxy")).is_ok_and(|b|sha256_hex(&b)==w.pod.digest),
                "the verifier did not acknowledge the copied role")
        })
        .then("the shared base image launches FORGE_ROLE from emptyDir with root filesystem writes disabled",|w,_|{
            let c=w.pod.role();
            let image=c["image"].as_str().unwrap_or("");
            let denied=w.pod.run(c,Some(&["/usr/bin/touch","/unexpected-root-write"]))?;
            ensure(w.boots[0].last().is_some_and(|o|o.name=="forge" && o.result.stdout==b"--config /opt/forge/private/config.json\n") &&
                forge_k8s::base_image::is_valid_forge_base_ref(image) && w.pod.init().iter().all(|i|i["image"]==image) &&
                c["command"]==json!(["/opt/forge/runtime/$(FORGE_ROLE)"]) && !denied.status.success() &&
                String::from_utf8_lossy(&denied.stderr).contains("Read-only file system"),"unexpected role launch or writable root")
        })
        .given("the init container can compare the hostPath binary bytes against the expected manifest digest",|w,_|check_volumes(w))
        .when("the staged file on the node is missing, truncated, or altered",|w,_|{
            let source=w.pod.root.join("release");
            let original=fs::read(&source).map_err(|e|e.to_string())?;
            fs::remove_file(&source).map_err(|e|e.to_string())?;
            w.boots.push(w.pod.start()?);
            for bytes in [&original[..original.len()/2],&vec![42; original.len()]] {
                fs::write(&source,bytes).map_err(|e|e.to_string())?;
                w.boots.push(w.pod.start()?);
            }
            Ok(())
        })
        .then("the init container exits non-zero and the FORGE_ROLE main container never starts",|w,_|{
            let missing=&w.boots[0];
            ensure(names(missing)==["stage-main-release"] && !missing[0].result.status.success()
                && output(&missing[0]).contains("No such file or directory"),"missing artifact did not stop volume setup")?;
            for bad in &w.boots[1..] {
                ensure(names(bad)==["stage-main-release","verify-main-release"] && bad[0].result.status.success() &&
                    !bad[1].result.status.success() && bad[1].result.stdout==b"/opt/forge/runtime/pg-proxy: FAILED\n" &&
                    output(&bad[1]).contains("checksum did NOT match"),"corruption did not stop at the digest check")?;
            } Ok(())
        })
        .given("the runtime chart can enforce read-only volume mounts and non-root security contexts",|w,_|check_volumes(w))
        .when("a running role process attempts to write or unlink inside the mounted hostPath directory",|w,_|{
            let stage=&w.pod.init()[0];
            for (container,op) in [(stage,"/usr/bin/truncate"),(stage,"/usr/bin/unlink"),(w.pod.role(),"/usr/bin/unlink")] {
                let mut argv=vec![op];
                if op=="/usr/bin/truncate"{argv.extend(["--size","0"]);}
                argv.push("/source/forge-role");
                let r=w.pod.run(container,Some(&argv))?;
                ensure(!r.status.success(),"node file mutation succeeded")?;
                w.refusals.push(String::from_utf8_lossy(&r.stderr).into_owned());
            } Ok(())
        })
        .then("the kernel denies the write and staged node artifacts remain intact",|w,_|{
            let role_mounts=w.pod.role()["volumeMounts"].as_array().ok_or("role mounts missing")?;
            ensure(w.refusals[0].contains("Read-only file system") &&
                (w.refusals[1].contains("Read-only file system") || w.refusals[1].contains("Device or resource busy")) &&
                w.refusals[2].contains("No such file or directory") &&
                role_mounts.iter().all(|m|m["name"]!=Value::from("release")) &&
                fs::read(w.pod.root.join("release")).is_ok_and(|b|sha256_hex(&b)==w.pod.digest),"source was writable, reachable from role, or changed")
        });
    assert_eq!(
        verify_scenarios(FEATURE, &steps, TITLES).unwrap().scenarios,
        TITLES.len()
    );
}
