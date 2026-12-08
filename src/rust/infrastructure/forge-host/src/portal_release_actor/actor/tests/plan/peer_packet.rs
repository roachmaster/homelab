//! Convert the next fixture release to the peer descriptor while preserving the prior packet.
use super::*;
use forge_ci_common::{native_policy, release_inputs::*};

pub(super) fn bind(ci: &Path, job: &mut Value, build: PeerBuild) {
    let action = job["ci_action_id"].as_str().unwrap();
    let packet_dir = ci.join(format!("{action}.artifacts"));
    let manifest_path = packet_dir.join("manifest.json");
    let mut manifest = decode(&std::fs::read(&manifest_path).unwrap()).unwrap();
    let wasm = b"\0asm\x01\0\0\0\x00\x02\x01s";
    let (policy, steps) = match build {
        PeerBuild::CargoCutover => (
            native_policy::cutover_policy_sha256().to_owned(),
            native_policy::cutover_policy_descriptor()["main_release_inputs"]["steps"].clone(),
        ),
        PeerBuild::StudioWorker => (
            native_policy::peer_policy_sha256(),
            json!(peer_build_steps()),
        ),
    };
    let checksum = sha(wasm);
    let mut additional_bytes = 0;
    if build == PeerBuild::StudioWorker {
        for (name, bytes) in [
            ("assets/studio.wasm", wasm.as_slice()),
            ("assets/studio.wasm.sha256", checksum.as_bytes()),
        ] {
            std::fs::write(packet_dir.join(name), bytes).unwrap();
            manifest["files"].as_array_mut().unwrap().push(json!({
                "path":name,"sha256":sha(bytes),"byte_count":bytes.len(),"executable":false
            }));
            additional_bytes += bytes.len();
        }
    }
    let commands = command_witness(build);
    manifest["commands"] = json!(commands);
    let manifest_raw = canonical(&manifest);
    std::fs::write(&manifest_path, &manifest_raw).unwrap();
    let portal_sha = sha(&manifest_raw);
    let receipt_path = ci.join(format!("{action}.json"));
    let mut receipt = decode(&std::fs::read(&receipt_path).unwrap()).unwrap();
    receipt["artifact_export"]["file_count"] = json!(manifest["files"].as_array().unwrap().len());
    let old_total = receipt["artifact_export"]["total_bytes"].as_u64().unwrap();
    receipt["artifact_export"]["total_bytes"] = json!(old_total + additional_bytes as u64);
    receipt["artifact_export"]["manifest_sha256"] = json!(&portal_sha);
    let files = workspace_file_map(|path| {
        Ok(if path == PEER_INDEX {
            INDEX_BYTES.to_vec()
        } else {
            path.as_bytes().to_vec()
        })
    })
    .unwrap();
    let map_digest = workspace_map_sha256(&files);
    let mut role_map = Map::new();
    for role in roles() {
        let binary = if role.name == "portal" {
            std::fs::read(packet_dir.join("bin/forge-ide-web-host")).unwrap()
        } else {
            role.name.as_bytes().to_vec()
        };
        role_map.insert(role.name.clone(),json!({
            "binary":format!("bin/{}",role.binary),"byte_count":binary.len(),"sha256":sha(&binary),
            "files_sha256":sha(&canonical(&manifest["files"])),
            "file_count":if role.name=="portal" {manifest["files"].as_array().unwrap().len()} else {1}
        }));
    }
    let release = json!({"schema_version":2,"source_commit":job["commit_sha"],"source_tree":job["tree_sha"],
        "action_id":action,"policy_sha256":policy,"toolchain_sha256":sha(b"toolchain"),
        "compiler_env":{},"host_platform":"linux","build_config":{},"portal_manifest_sha256":portal_sha,
        "workspace_files":files,"workspace_map_sha256":map_digest,"build_steps":steps,
        "build_commands":commands,"roles":role_map});
    let raw = canonical(&release);
    std::fs::write(ci.join(format!("{action}.release-inputs.json")), &raw).unwrap();
    receipt["policy_sha256"] = json!(policy);
    receipt["release_build_inputs"] = json!({"schema_version":2,"manifest_sha256":sha(&raw),
        "workspace_map_sha256":map_digest,"policy_sha256":policy,"role_count":roles().len(),
        "portal_manifest_sha256":portal_sha});
    let raw = canonical(&receipt);
    std::fs::write(receipt_path, &raw).unwrap();
    job["ci_receipt_sha256"] = json!(sha(&raw));
}
