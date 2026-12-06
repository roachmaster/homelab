//! Bind a healthy Deployment observation to the artifact the running role actually selects.
use super::Input;
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock};

/// Compare the observed kubelet exec action to the same versioned probe selected by Helm.
fn declared_health_probe(probe: &Value, role: &str) -> bool {
    static COMMANDS: LazyLock<Option<Value>> = LazyLock::new(|| {
        serde_yaml_ng::from_str(include_str!(
            "../../../../../src/resources/deploy/k8s/charts/forge-runtime/files/role-readiness.yaml"
        ))
        .ok()
    });
    let expected = COMMANDS
        .as_ref()
        .and_then(|roles| roles.get(role))
        .and_then(Value::as_array);
    expected
        .is_some_and(|argv| !argv.is_empty() && probe["exec"]["command"].as_array() == Some(argv))
        && ["httpGet", "tcpSocket", "grpc"]
            .iter()
            .all(|key| probe.get(*key).is_none())
}

fn named<'a>(list: &'a Value, name: &str) -> Option<&'a Value> {
    let mut matches = list.as_array()?.iter().filter(|item| item["name"] == name);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn role_env(container: &Value, role: &str) -> bool {
    named(&container["env"], "FORGE_ROLE")
        .is_some_and(|v| v == &json!({"name":"FORGE_ROLE","value":role}))
}

fn mount(container: &Value, expected: &Value) -> bool {
    named(
        &container["volumeMounts"],
        expected["name"].as_str().unwrap(),
    ) == Some(expected)
}

fn same_image(container: &Value, image: &str) -> bool {
    container["image"] == image && container["securityContext"]["readOnlyRootFilesystem"] == true
}

/// Require a single stage writer, a read-only verifier, and the role that executes the verified copy.
pub(super) fn consumes_verified_copy(
    pod: &Value,
    release: &str,
    image: &str,
    input: &Input,
) -> bool {
    let Some(inits) = pod["initContainers"].as_array() else {
        return false;
    };
    let [stage, verify, extra @ ..] = inits.as_slice() else {
        return false;
    };
    let Some(containers) = pod["containers"].as_array() else {
        return false;
    };
    let Some(role) = named(&pod["containers"], "forge") else {
        return false;
    };
    let source = json!({"name":"release","mountPath":"/source/forge-role","subPath":format!("releases/{}/bin/{}",input.commit,input.role.binary()),"readOnly":true});
    let writable = json!({"name":"runtime","mountPath":"/opt/forge/runtime"});
    let readonly = json!({"name":"runtime","mountPath":"/opt/forge/runtime","readOnly":true});
    let checksum = json!({"name":"declaration","mountPath":"/declaration","readOnly":true});
    // A later init or sidecar with write access could replace bytes after sha256sum.
    let has_no_writer = extra.iter().chain(containers).all(|c| {
        c["volumeMounts"].is_null()
            || c["volumeMounts"].as_array().is_some_and(|mounts| {
                mounts
                    .iter()
                    .all(|m| m["name"] != "runtime" || m["readOnly"] == true)
            })
    });
    let role_path = Path::new("/opt/forge/runtime");
    let direct_role_mount = role["volumeMounts"].as_array().is_some_and(|mounts| {
        mounts.iter().all(|m| {
            m["name"] == "runtime"
                || m["mountPath"].as_str().is_some_and(|p| {
                    !role_path.starts_with(p) && !Path::new(p).starts_with(role_path)
                })
        })
    });
    has_no_writer
        && direct_role_mount
        && named(&pod["volumes"], "runtime").is_some_and(|v| v["emptyDir"].is_object())
        && named(&pod["volumes"], "declaration")
            .is_some_and(|v| v["configMap"]["name"] == release && v["configMap"]["items"].is_null())
        && stage["name"] == "stage-main-release"
        && same_image(stage, image)
        && role_env(stage, input.role.name())
        && stage["command"] == json!(["/usr/bin/cp"])
        && stage["args"]
            == json!([
                "--no-preserve=ownership",
                "--",
                "/source/forge-role",
                "/opt/forge/runtime/$(FORGE_ROLE)"
            ])
        && stage["volumeMounts"]
            .as_array()
            .is_some_and(|m| m.len() == 2)
        && mount(stage, &source)
        && mount(stage, &writable)
        && verify["name"] == "verify-main-release"
        && same_image(verify, image)
        && verify["command"]
            == json!([
                "/usr/bin/sha256sum",
                "--check",
                "--strict",
                "/declaration/checksum"
            ])
        && (verify["args"].is_null() || verify["args"] == json!([]))
        && verify["volumeMounts"]
            .as_array()
            .is_some_and(|m| m.len() == 2)
        && mount(verify, &readonly)
        && mount(verify, &checksum)
        && same_image(role, image)
        && role_env(role, input.role.name())
        && role["command"] == json!(["/opt/forge/runtime/$(FORGE_ROLE)"])
        && declared_health_probe(&role["readinessProbe"], input.role.name())
        && mount(role, &readonly)
}
