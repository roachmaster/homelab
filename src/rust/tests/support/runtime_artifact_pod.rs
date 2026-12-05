//! Representative Kubernetes readback from the forge-runtime PVC-backed role declaration.
use serde_json::{json, Value};

pub fn pod(
    role: &str,
    binary: &str,
    release: &str,
    claim: &str,
    commit: &str,
    image: &str,
) -> Value {
    let security = json!({"readOnlyRootFilesystem":true,"allowPrivilegeEscalation":false,"capabilities":{"drop":["ALL"]}});
    let env = json!([{"name":"FORGE_ROLE","value":role}]);
    let writable = json!({"name":"runtime","mountPath":"/opt/forge/runtime"});
    let readonly = json!({"name":"runtime","mountPath":"/opt/forge/runtime","readOnly":true});
    let probe = match role {
        "pg-proxy" => json!([
            "/usr/bin/curl",
            "--fail",
            "--silent",
            "--max-time",
            "3",
            "http://127.0.0.1:18087/health"
        ]),
        "event-relay" => json!(["/usr/bin/test", "-f", "/run/forge-relay-state/ready"]),
        "ci" => json!([
            "/usr/bin/curl",
            "--fail",
            "--silent",
            "--output",
            "/dev/null",
            "--max-time",
            "3",
            "--header",
            "@/opt/forge/private/operator.header",
            "--header",
            "Content-Type: application/json",
            "--header",
            "Forge-Envelope-Version: 1",
            "--header",
            "Forge-Contract-Version: 1",
            "--header",
            "Forge-Destination: ci.pipeline.plan",
            "--header",
            "Forge-Request-Id: k3s-readiness",
            "--data",
            r#"{"scope":"main"}"#,
            "http://127.0.0.1:8792/forge/v1/dispatch"
        ]),
        other => panic!("missing promotion fixture for {other}"),
    };
    json!({
        "volumes":[{"name":"release","persistentVolumeClaim":{"claimName":claim,"readOnly":true}},
            {"name":"runtime","emptyDir":{}},{"name":"declaration","configMap":{"name":release,"defaultMode":420}}],
        "initContainers":[
            {"name":"stage-main-release","image":image,"securityContext":security,"env":env,"command":["/usr/bin/cp"],
            "args":["--no-preserve=ownership","--","/source/forge-role","/opt/forge/runtime/$(FORGE_ROLE)"],
            "volumeMounts":[{"name":"release","mountPath":"/source/forge-role","readOnly":true,
            "subPath":format!("releases/{commit}/bin/{binary}")},writable]},
            {"name":"verify-main-release","image":image,"securityContext":security,
            "command":["/usr/bin/sha256sum","--check","--strict","/declaration/checksum"],
            "volumeMounts":[readonly,{"name":"declaration","mountPath":"/declaration","readOnly":true}]}],
        "containers":[{"name":"forge","image":image,"securityContext":security,"env":env,
            "command":["/opt/forge/runtime/$(FORGE_ROLE)"],"readinessProbe":{"exec":{"command":probe},"periodSeconds":5},"volumeMounts":[readonly]}]
    })
}
