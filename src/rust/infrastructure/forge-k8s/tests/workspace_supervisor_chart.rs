//! Render the tracked installation through the Forge Helm client and compare actual Pod specs.
use forge_clients::process::{boot::Config, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

#[test]
fn writer_credential_and_git_egress_stay_confined_to_writer_template_and_off_llm_implement_pods() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let k8s_root = root.join("src/resources/deploy/k8s");

    // 1. Writer template mounts forge-workspace-git-writer read-only on /home/forge only.
    let writer_tpl =
        fs::read_to_string(k8s_root.join("charts/forge-runtime/templates/_workspace-writer.tpl"))
            .unwrap();
    assert!(writer_tpl.contains("secretName: forge-workspace-git-writer"));
    assert!(writer_tpl.contains("name: git-writer, mountPath: /home/forge, readOnly: true"));
    assert!(!writer_tpl.contains("forge-workspace-git-reader"));

    // 2. Mission Control workspace supervisor overlay declares bounded GitHub HTTPS CIDRs.
    let sup_overlay = fs::read_to_string(
        k8s_root.join("environments/mission-control/forge-workspace-supervisor.yaml"),
    )
    .unwrap();
    let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&sup_overlay).unwrap();
    let cidrs = parsed["workspaceSupervisor"]["gitCidrs"]
        .as_sequence()
        .expect("workspaceSupervisor.gitCidrs must be declared");
    assert_eq!(cidrs.len(), 2);
    assert_eq!(cidrs[0].as_str(), Some("140.82.112.0/20"));
    assert_eq!(cidrs[1].as_str(), Some("192.30.252.0/22"));

    // 3. Admission policies allow `publish` on writer Jobs and forbid git-writer secret outside writers.
    let writer_adm = fs::read_to_string(
        k8s_root.join("charts/forge-runtime/templates/workspace-writer-admission.yaml"),
    )
    .unwrap();
    assert!(writer_adm.contains("['prepare','continue','abort','publish']"));
    assert!(writer_adm.contains("forge-workspace-git-writer"));

    let pod_adm = fs::read_to_string(
        k8s_root.join("charts/forge-runtime/templates/workspace-pod-admission.yaml"),
    )
    .unwrap();
    assert!(pod_adm.contains("forge-workspace-git-writer"));

    // 4. LLM coverage-implement template stays completely Git-token-free and GitHub-egress-free.
    for rel in [
        "charts/forge-agent-coverage/templates/implementation.yaml",
        "charts/forge-agent-coverage/templates/job.yaml",
        "charts/forge-runtime/templates/agent-proxy-smoke.yaml",
    ] {
        let raw = fs::read_to_string(k8s_root.join(rel)).unwrap();
        assert!(
            !raw.contains("forge-workspace-git-writer")
                && !raw.contains("forge-workspace-git-reader")
                && !raw.contains(".netrc")
                && !raw.contains("140.82.112.0"),
            "{rel} must not mount Git credentials or GitHub egress"
        );
    }
}

#[test]
#[ignore = "requires the installed Helm client"]
fn supervisor_renders_one_confined_job_and_grant_destination_per_agent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        Config::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let out = render
        .run(HelmTemplateInput {
            release: "forge-workspace-supervisor".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![root
                .join("src/resources/deploy/k8s/environments/mission-control/forge-workspace-supervisor.yaml")],
            set_values: Default::default(),
            set_string_values: Default::default(),
        })
        .unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect();
    let get = |kind: &str, name: &str| {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap()
    };
    let bundle: Value = serde_json::from_str(
        get("ConfigMap", "forge-workspace-job-templates")["data"]["job.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle.as_object().unwrap().len(), 4);
    assert!(docs.iter().all(|d| d["kind"] != "Job"));
    for name in ["grok", "codex", "agy", "muse"] {
        let param = format!("forge-{name}-writer");
        let spec = &bundle[name]["spec"]["template"]["spec"];
        assert_eq!(spec, &get("PodTemplate", &param)["template"]["spec"]);
        assert_eq!(spec["automountServiceAccountToken"], false);
        assert!(!spec["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.get("hostPath").is_some()));
        assert_eq!(spec["initContainers"][0]["name"], "stage-writer-tools");
        assert_eq!(spec["initContainers"][0]["command"][0], "/usr/bin/install");
        assert_eq!(
            spec["initContainers"][1]["command"],
            serde_json::json!(["/run/forge-tools/forge-proxy-bootstrap", "--writer"])
        );
        assert_eq!(spec["initContainers"][2]["command"][1], "--await-grant");
        assert_eq!(
            spec["containers"][0]["command"][0],
            "/run/forge-version/forge-workspace-job"
        );
        // The muse CLI's bwrap sandbox needs root + privileged (see the
        // workspace-writer template comment); the other agents stay confined.
        let writer_security = &spec["containers"][0]["securityContext"];
        if name == "muse" {
            assert_eq!(spec["securityContext"]["runAsUser"], 0);
            assert_eq!(spec["securityContext"]["runAsNonRoot"], false);
            assert_eq!(writer_security["privileged"], true);
            assert!(writer_security["capabilities"]["add"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "NET_ADMIN"));
        } else {
            assert_eq!(spec["securityContext"]["runAsUser"], 1000);
            assert_eq!(spec["securityContext"]["runAsNonRoot"], true);
            assert!(writer_security.get("privileged").is_none());
        }
        let volumes = spec["volumes"].as_array().unwrap();
        assert!(volumes
            .iter()
            .any(|v| v["persistentVolumeClaim"]["claimName"]
                == format!("forge-{name}-proxy-smoke-workspace")));
        // Only the writer container mounts forge-workspace-git-writer read-only at /home/forge.
        assert!(volumes.iter().any(|v| v["name"] == "git-writer"
            && v["secret"]["secretName"] == "forge-workspace-git-writer"));
        assert!(!volumes
            .iter()
            .any(|v| v["secret"]["secretName"] == "forge-workspace-git-reader"));
        assert!(spec["containers"][0]["volumeMounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "git-writer"
                && m["mountPath"] == "/home/forge"
                && m["readOnly"] == true));
        for init in spec["initContainers"].as_array().unwrap() {
            assert!(
                !init["volumeMounts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["name"] == "git-writer"),
                "initContainer {} must not mount git-writer secret",
                init["name"]
            );
        }
        let grant = format!("forge-{name}-writer-grant");
        assert!(volumes.iter().any(|v| v["configMap"]["name"] == grant));
        get("ConfigMap", &grant);
        for policy in [
            format!("forge-workspace-writer-{name}"),
            format!("forge-{name}-workspace-pods"),
        ] {
            let bound = &get("ValidatingAdmissionPolicyBinding", &policy)["spec"];
            assert_eq!(bound["validationActions"], serde_json::json!(["Deny"]));
            assert_eq!(bound["paramRef"]["name"], param);
            assert_eq!(bound["paramRef"]["parameterNotFoundAction"], "Deny");
            assert_eq!(
                get("ValidatingAdmissionPolicy", &policy)["spec"]["failurePolicy"],
                "Fail"
            );
        }
    }
    let rules = get("Role", "forge-workspace-supervisor")["rules"]
        .as_array()
        .unwrap();
    assert!(rules.iter().all(
        |r| r["resources"].as_array().unwrap().iter().all(|k| matches!(
            k.as_str(),
            Some("jobs" | "pods" | "configmaps" | "podtemplates")
        ))
    ));
    for r in rules
        .iter()
        .filter(|r| r["verbs"].as_array().unwrap().iter().any(|v| v == "update"))
    {
        assert_eq!(r["resources"], serde_json::json!(["configmaps"]));
        assert_eq!(r["resourceNames"].as_array().unwrap().len(), 4);
    }
    let sup_pod = &get("Deployment", "forge-workspace-supervisor")["spec"]["template"]["spec"];
    assert_eq!(
        sup_pod["initContainers"][0]["name"],
        "stage-supervisor-tools"
    );
    assert_eq!(
        sup_pod["containers"][0]["command"],
        serde_json::json!(["/run/forge-tools/forge-workspace-control", "--supervise"])
    );

    // Writer NetworkPolicy allows kube-dns (53) + declared GitHub HTTPS CIDRs on TCP 443 only.
    let writer_net = get("NetworkPolicy", "forge-workspace-writer");
    let egress = writer_net["spec"]["egress"].as_array().unwrap();
    assert_eq!(egress.len(), 3);
    let rendered_cidrs: Vec<&str> = egress[1..]
        .iter()
        .map(|rule| {
            assert_eq!(
                rule["ports"],
                serde_json::json!([{"port": 443, "protocol": "TCP"}])
            );
            rule["to"][0]["ipBlock"]["cidr"].as_str().unwrap()
        })
        .collect();
    assert_eq!(rendered_cidrs, vec!["140.82.112.0/20", "192.30.252.0/22"]);

    // Reject overly broad or private gitCidrs at Helm render time.
    for bad_cidr in ["0.0.0.0/0", "192.168.4.0/24", "10.43.0.0/16"] {
        let mut set_values = BTreeMap::new();
        set_values.insert(
            "workspaceSupervisor.gitCidrs[0]".into(),
            bad_cidr.to_string(),
        );
        assert!(
            render
                .run(HelmTemplateInput {
                    release: "forge-workspace-supervisor".into(),
                    namespace: "cicd".into(),
                    chart_dir: "forge-runtime".into(),
                    values_files: vec![root.join(
                        "src/resources/deploy/k8s/environments/mission-control/forge-workspace-supervisor.yaml"
                    )],
                    set_values,
                    set_string_values: Default::default(),
                })
                .is_err(),
            "unsafe gitCidr {bad_cidr} must fail Helm render"
        );
    }

    // LLM coverage-implement chart renders with zero Git secret mounts and zero GitHub egress.
    for (agent, assigned_crate, release, host, ip) in [
        (
            "agy",
            "forge-work-worker",
            "forge-agy-coverage-implement-1",
            "cloudcode-pa.googleapis.com",
            "142.250.190.10",
        ),
        (
            "grok",
            "forge-work-publication",
            "forge-grok-coverage-implement-1",
            "api.x.ai",
            "104.18.26.170",
        ),
    ] {
        let mut set_string = BTreeMap::new();
        set_string.insert("phase".into(), "implement".into());
        set_string.insert("agent".into(), agent.into());
        set_string.insert("crate".into(), assigned_crate.into());
        set_string.insert("image".into(), "localhost/forge-base:latest".into());
        set_string.insert("assignment".into(), "offline contract check".into());
        set_string.insert(
            format!("endpoints.{}", host.replace('.', "\\.")),
            ip.into(),
        );
        let cov_out = render
            .run(HelmTemplateInput {
                release: release.into(),
                namespace: "cicd".into(),
                chart_dir: "forge-agent-coverage".into(),
                values_files: Vec::new(),
                set_values: Default::default(),
                set_string_values: set_string,
            })
            .unwrap();
        assert!(!cov_out.manifest_yaml.contains("forge-workspace-git-writer"));
        assert!(!cov_out.manifest_yaml.contains("forge-workspace-git-reader"));
        assert!(!cov_out.manifest_yaml.contains(".netrc"));
        assert!(!cov_out.manifest_yaml.contains("140.82.112.0"));
    }
}
