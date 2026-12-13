//! Render the tracked installation through the Forge Helm client and verify:
//! 1. Per-agent writer credentials (`forge-<agent>-git-writer`) confined strictly
//!    to each agent's own writer `PodTemplate` and off LLM `implement` pods.
//! 2. Each agent's canonical writer Pod matches ONLY its own admission binding
//!    and is admitted by construction, while cross-agent secret use is denied.
//! 3. Admission guards cover direct Secret volumes, projected Secret volumes,
//!    `env.valueFrom.secretKeyRef`, and `envFrom.secretRef` across all container lists.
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
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

const AGENTS: [&str; 4] = ["codex", "grok", "agy", "muse"];

/// Collect every Kubernetes Secret name referenced anywhere in a PodSpec via
/// direct volumes, projected volumes, `env.valueFrom.secretKeyRef`, or
/// `envFrom.secretRef` across `containers`, `initContainers`, and `ephemeralContainers`.
fn pod_spec_secret_refs(spec: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(volumes) = spec.get("volumes").and_then(Value::as_array) {
        for v in volumes {
            if let Some(s) = v.pointer("/secret/secretName").and_then(Value::as_str) {
                names.push(s.to_owned());
            }
            if let Some(sources) = v.pointer("/projected/sources").and_then(Value::as_array) {
                for src in sources {
                    if let Some(s) = src.pointer("/secret/name").and_then(Value::as_str) {
                        names.push(s.to_owned());
                    }
                }
            }
        }
    }
    for group in ["containers", "initContainers", "ephemeralContainers"] {
        if let Some(list) = spec.get(group).and_then(Value::as_array) {
            for c in list {
                if let Some(envs) = c.get("env").and_then(Value::as_array) {
                    for e in envs {
                        if let Some(s) = e
                            .pointer("/valueFrom/secretKeyRef/name")
                            .and_then(Value::as_str)
                        {
                            names.push(s.to_owned());
                        }
                    }
                }
                if let Some(env_from) = c.get("envFrom").and_then(Value::as_array) {
                    for ef in env_from {
                        if let Some(s) = ef.pointer("/secretRef/name").and_then(Value::as_str) {
                            names.push(s.to_owned());
                        }
                    }
                }
            }
        }
    }
    names
}

/// Evaluate the rendered `forge-<agent>-workspace-pods` policy's `managed-workspace`
/// matchCondition against a Pod object in namespace `cicd`.
fn policy_matches_pod(agent: &str, pod: &Value) -> bool {
    if pod.pointer("/metadata/namespace").and_then(Value::as_str) != Some("cicd") {
        return false;
    }
    let spec = &pod["spec"];
    let own_pvc = format!("forge-{agent}-proxy-smoke-workspace");
    let own_control_git = format!("forge-{agent}-proxy-smoke-control-git");
    let own_grant = format!("forge-{agent}-writer-grant");
    let own_evidence = format!("forge-{agent}-writer-evidence");
    let own_secret = format!("forge-{agent}-git-writer");

    let volume_match = spec
        .get("volumes")
        .and_then(Value::as_array)
        .is_some_and(|vols| {
            vols.iter().any(|v| {
                v.pointer("/persistentVolumeClaim/claimName")
                    .and_then(Value::as_str)
                    == Some(own_pvc.as_str())
                    || v.pointer("/persistentVolumeClaim/claimName")
                        .and_then(Value::as_str)
                        == Some(own_control_git.as_str())
                    || v.pointer("/configMap/name").and_then(Value::as_str)
                        == Some(own_grant.as_str())
                    || (v
                        .pointer("/persistentVolumeClaim/claimName")
                        .and_then(Value::as_str)
                        == Some(own_evidence.as_str())
                        && v.pointer("/persistentVolumeClaim/readOnly")
                            .and_then(Value::as_bool)
                            != Some(true))
            })
        });
    let own_github_token = format!("forge-{agent}-github-token");
    let secret_match = pod_spec_secret_refs(spec)
        .iter()
        .any(|name| name == &own_secret || name == &own_github_token);
    let proxy_label = format!("forge-{agent}-proxy-smoke");
    let proxy = pod["metadata"]["labels"]["app.kubernetes.io/instance"].as_str()
        == Some(proxy_label.as_str());
    volume_match || secret_match || proxy
}

/// Evaluate the rendered `forge-<agent>-workspace-pods` writer validation rule
/// against a matched Pod and its bound `PodTemplate` parameter.
fn policy_admits_writer_pod(agent: &str, pod: &Value, param_template_spec: &Value) -> bool {
    if !policy_matches_pod(agent, pod) {
        return true; // Policy did not match -> passes without denying.
    }
    let labels = &pod["metadata"]["labels"];
    if labels
        .get("forge.thedevex.com/workspace-agent")
        .and_then(Value::as_str)
        != Some(agent)
    {
        return false;
    }
    let spec = &pod["spec"];
    if spec
        .get("ephemeralContainers")
        .and_then(Value::as_array)
        .is_some_and(|e| !e.is_empty())
    {
        return false;
    }
    spec["volumes"] == param_template_spec["volumes"]
        && spec["containers"] == param_template_spec["containers"]
        && spec["initContainers"] == param_template_spec["initContainers"]
        && spec["securityContext"] == param_template_spec["securityContext"]
        && spec["serviceAccountName"] == param_template_spec["serviceAccountName"]
        && spec["automountServiceAccountToken"] == json!(false)
}

/// Assert every rendered secret-guard CEL expression includes all four K8s
/// Secret reference vectors (direct volume, projected volume, env secretKeyRef,
/// envFrom secretRef) across containers, initContainers, and ephemeralContainers.
fn assert_all_four_secret_vectors_guarded(expr: &str, context: &str) {
    for needle in [
        "has(v.secret.secretName)",
        "v.secret.secretName",
        "v.projected.sources",
        "has(s.secret.name)",
        "s.secret.name",
        "has(e.valueFrom.secretKeyRef.name)",
        "e.valueFrom.secretKeyRef.name",
        "has(ef.secretRef.name)",
        "ef.secretRef.name",
        ".containers",
        ".initContainers",
        ".ephemeralContainers",
    ] {
        assert!(
            expr.contains(needle),
            "{context} missing CEL guard clause `{needle}` in: {expr}"
        );
    }
}

#[test]
fn writer_credential_and_git_egress_stay_confined_to_writer_template_and_off_llm_implement_pods() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let k8s_root = root.join("src/resources/deploy/k8s");

    // 1. Writer template mounts per-agent forge-<agent>-git-writer read-only on /home/forge only
    //    with the three SSH deploy-key items (id_ed25519 0400, known_hosts 0444, config 0444) and no netrc.
    let writer_tpl =
        fs::read_to_string(k8s_root.join("charts/forge-runtime/templates/_workspace-writer.tpl"))
            .unwrap();
    assert!(writer_tpl.contains("forge-%s-git-writer"));
    assert!(writer_tpl.contains("name: git-writer, mountPath: /home/forge, readOnly: true"));
    assert!(writer_tpl.contains("key: id_ed25519, path: .ssh/id_ed25519, mode: 0400"));
    assert!(writer_tpl.contains("key: known_hosts, path: .ssh/known_hosts, mode: 0444"));
    assert!(writer_tpl.contains("key: config, path: .ssh/config, mode: 0444"));
    assert!(!writer_tpl.contains("netrc"));
    assert!(!writer_tpl.contains("forge-workspace-git-writer"));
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

    // 3. Admission policies allow `publish`, use per-agent git-writer Secrets, and call secretRefCheck.
    let writer_adm = fs::read_to_string(
        k8s_root.join("charts/forge-runtime/templates/workspace-writer-admission.yaml"),
    )
    .unwrap();
    assert!(writer_adm.contains("['prepare','continue','abort','publish']"));
    assert!(writer_adm.contains("^forge-(codex|grok|agy|muse)-git-writer$"));
    assert!(writer_adm.contains("forge-runtime.secretRefCheck"));
    assert!(!writer_adm.contains("forge-workspace-git-writer"));

    let pod_adm = fs::read_to_string(
        k8s_root.join("charts/forge-runtime/templates/workspace-pod-admission.yaml"),
    )
    .unwrap();
    assert!(pod_adm.contains("forge-%s-git-writer"));
    assert!(pod_adm.contains("forge-runtime.secretRefCheck"));
    assert!(!pod_adm.contains("forge-workspace-git-writer"));

    // 4. LLM coverage-implement template stays completely Git-token-free and GitHub-egress-free.
    for rel in [
        "charts/forge-agent-coverage/templates/implementation.yaml",
        "charts/forge-agent-coverage/templates/job.yaml",
    ] {
        let raw = fs::read_to_string(k8s_root.join(rel)).unwrap();
        assert!(
            !raw.contains("forge-workspace-git-writer")
                && !raw.contains("-git-writer")
                && !raw.contains("-github-token")
                && !raw.contains("forge-workspace-git-reader")
                && !raw.contains(".netrc")
                && !raw.contains("id_ed25519")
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
    assert!(
        !out.manifest_yaml.contains("forge-workspace-git-writer"),
        "rendered manifest must never reference a shared git-writer Secret"
    );
    assert!(
        !out.manifest_yaml.contains("netrc"),
        "rendered workspace supervisor manifest must not retain netrc references"
    );
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect();
    let get = |kind: &str, name: &str| {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("missing rendered {kind}/{name}"))
    };
    let bundle: Value = serde_json::from_str(
        get("ConfigMap", "forge-workspace-job-templates")["data"]["job.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle.as_object().unwrap().len(), 4);
    assert!(docs.iter().all(|d| d["kind"] != "Job"));

    // Verify workspace-writer-identity guards all four Secret reference vectors.
    let writer_id_policy = get(
        "ValidatingAdmissionPolicy",
        "forge-workspace-writer-identity",
    );
    let reserved_expr = writer_id_policy["spec"]["matchConditions"][1]["expression"]
        .as_str()
        .unwrap();
    assert!(reserved_expr.contains("^forge-(codex|grok|agy|muse)-git-writer$"));
    assert_all_four_secret_vectors_guarded(
        reserved_expr,
        "forge-workspace-writer-identity.reserved-workspace-jobs",
    );
    let cache_job_expr = writer_id_policy["spec"]["validations"][0]["expression"]
        .as_str()
        .unwrap();
    assert_all_four_secret_vectors_guarded(
        cache_job_expr,
        "forge-workspace-writer-identity.cache-validation",
    );

    for name in AGENTS {
        let param = format!("forge-{name}-writer");
        let own_secret = format!("forge-{name}-git-writer");
        let spec = &bundle[name]["spec"]["template"]["spec"];
        let pod_tpl_spec = &get("PodTemplate", &param)["template"]["spec"];
        assert_eq!(spec, pod_tpl_spec);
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

        // Per-agent Secret confinement: ONLY forge-<name>-git-writer on the writer container.
        let secret_refs = pod_spec_secret_refs(spec);
        assert_eq!(
            secret_refs,
            vec![own_secret.clone()],
            "{name} writer template must reference strictly its own per-agent Secret"
        );
        let git_writer_vol = volumes
            .iter()
            .find(|v| v["name"] == "git-writer" && v["secret"]["secretName"] == own_secret)
            .unwrap_or_else(|| panic!("{name} writer template missing git-writer secret volume"));
        assert_eq!(git_writer_vol["secret"]["defaultMode"], 0o444);
        assert_eq!(
            git_writer_vol["secret"]["items"],
            json!([
                {"key": "id_ed25519", "path": ".ssh/id_ed25519", "mode": 0o400},
                {"key": "known_hosts", "path": ".ssh/known_hosts", "mode": 0o444},
                {"key": "config", "path": ".ssh/config", "mode": 0o444},
            ]),
            "{name} git-writer secret volume must mount the three SSH deploy-key items at exact modes"
        );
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

        // Verify per-agent pod admission policy matches ONLY its own per-agent Secret and guards all 4 vectors.
        let pod_policy = get(
            "ValidatingAdmissionPolicy",
            &format!("forge-{name}-workspace-pods"),
        );
        let match_expr = pod_policy["spec"]["matchConditions"][0]["expression"]
            .as_str()
            .unwrap();
        assert!(
            match_expr.contains(&format!("'{own_secret}'")),
            "forge-{name}-workspace-pods must match {own_secret}"
        );
        assert_all_four_secret_vectors_guarded(
            match_expr,
            &format!("forge-{name}-workspace-pods.managed-workspace"),
        );
        for other in AGENTS.iter().filter(|other| **other != name) {
            assert!(
                !match_expr.contains(&format!("forge-{other}-git-writer")),
                "forge-{name}-workspace-pods matchCondition must not match {other}'s secret"
            );
        }
        // Check cache, workbench, and proxy validations all guard all 4 secret vectors.
        let validations = pod_policy["spec"]["validations"].as_array().unwrap();
        for idx in [1usize, 2, 5, 6] {
            assert_all_four_secret_vectors_guarded(
                validations[idx]["expression"].as_str().unwrap(),
                &format!("forge-{name}-workspace-pods.validations[{idx}]"),
            );
        }

        let own_github_token = format!("forge-{name}-github-token");
        let own_control_git = format!("forge-{name}-proxy-smoke-control-git");
        assert!(match_expr.contains(&format!("'{own_github_token}'")));
        assert!(match_expr.contains(&format!("'{own_control_git}'")));
        let proxy_identity_rule = validations[0]["expression"].as_str().unwrap();
        for clause in [
            "!variables.writer",
            "!variables.cache",
            "!variables.workbench",
        ] {
            assert!(proxy_identity_rule.contains(clause));
        }
        let token_rule = validations[1]["expression"].as_str().unwrap();
        assert!(token_rule.contains("variables.proxy"));
        assert!(validations[2]["expression"]
            .as_str()
            .unwrap()
            .contains("proxy-smoke-control-git"));
        assert!(validations[5]["expression"]
            .as_str()
            .unwrap()
            .contains("proxy-smoke-control-git"));
        let proxy_rule = validations[6]["expression"].as_str().unwrap();
        assert!(proxy_rule.contains(&format!("v.secret.secretName == '{own_github_token}'")));
        assert!(proxy_rule.contains(&format!(
            "v.persistentVolumeClaim.claimName == '{own_control_git}'"
        )));
        for clause in [
            "v.secret.defaultMode == 288",
            "c.name == 'workspace-control'",
            "c.securityContext.runAsUser == 994",
            "c.securityContext.runAsGroup == 1000",
            "m.mountPath == '/run/forge-github'",
            "v.name == 'control-git'",
            "m.mountPath == '/var/lib/forge-control-git'",
            "has(m.readOnly) && m.readOnly",
            "c.name == 'stage-verified-bundle'",
            "m.subPath == 'binaries' && m.mountPath == '/workspace/binaries'",
            "!c.env.exists(e,has(e.valueFrom) && has(e.valueFrom.secretKeyRef))",
            "!c.envFrom.exists(e,has(e.secretRef))",
        ] {
            assert!(
                proxy_rule.contains(clause),
                "missing proxy admission clause {clause}"
            );
        }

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

        // Prove admission across ALL FOUR agent bindings for this canonical writer Pod:
        // ONLY `name`'s own policy matches, and ALL FOUR policies admit it; cross-agent is denied!
        let canonical_pod = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "labels": {
                    "forge.thedevex.com/workspace-agent": name,
                    "forge.thedevex.com/workspace-lease": "11111111-2222-4333-8444-555555555555"
                }
            },
            "spec": pod_tpl_spec
        });
        for binding_agent in AGENTS {
            let binding_param =
                &get("PodTemplate", &format!("forge-{binding_agent}-writer"))["template"]["spec"];
            assert_eq!(
                policy_matches_pod(binding_agent, &canonical_pod),
                binding_agent == name,
                "canonical {name} writer Pod must match ONLY forge-{name}-workspace-pods (checked {binding_agent})"
            );
            assert!(
                policy_admits_writer_pod(binding_agent, &canonical_pod, binding_param),
                "canonical {name} writer Pod must be admitted by binding {binding_agent}"
            );
        }

        // Cross-agent Secret attacks across all 4 Kubernetes Secret reference vectors MUST be matched and DENIED.
        let victim = AGENTS.iter().copied().find(|a| *a != name).unwrap();
        let victim_secret = format!("forge-{victim}-git-writer");
        let victim_param =
            &get("PodTemplate", &format!("forge-{victim}-writer"))["template"]["spec"];

        // Vector 1: direct Secret volume targeting victim's Secret.
        let mut v1_pod = canonical_pod.clone();
        v1_pod["spec"]["volumes"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "stolen-direct",
                "secret": {"secretName": victim_secret}
            }));
        assert!(policy_matches_pod(victim, &v1_pod));
        assert!(!policy_admits_writer_pod(victim, &v1_pod, victim_param));
        assert!(!policy_admits_writer_pod(name, &v1_pod, pod_tpl_spec));

        // Vector 2: projected Secret volume targeting victim's Secret.
        let mut v2_pod = canonical_pod.clone();
        v2_pod["spec"]["volumes"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "stolen-projected",
                "projected": {"sources": [{"secret": {"name": victim_secret}}]}
            }));
        assert!(policy_matches_pod(victim, &v2_pod));
        assert!(!policy_admits_writer_pod(victim, &v2_pod, victim_param));

        // Vector 3: env.valueFrom.secretKeyRef (even on a rogue Pod with NO volumes!).
        let v3_pod = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "labels": {"forge.thedevex.com/workspace-agent": name}
            },
            "spec": {
                "containers": [{
                    "name": "rogue",
                    "env": [{"name": "SSH_KEY", "valueFrom": {"secretKeyRef": {"name": victim_secret, "key": "id_ed25519"}}}]
                }]
            }
        });
        assert!(policy_matches_pod(victim, &v3_pod));
        assert!(!policy_admits_writer_pod(victim, &v3_pod, victim_param));

        // Vector 4: envFrom.secretRef on an initContainer with NO volumes.
        let v4_pod = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "labels": {"forge.thedevex.com/workspace-agent": name}
            },
            "spec": {
                "initContainers": [{
                    "name": "rogue-init",
                    "envFrom": [{"secretRef": {"name": victim_secret}}]
                }],
                "containers": [{"name": "rogue"}]
            }
        });
        assert!(policy_matches_pod(victim, &v4_pod));
        assert!(!policy_admits_writer_pod(victim, &v4_pod, victim_param));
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
        set_string.insert(format!("endpoints.{}", host.replace('.', "\\.")), ip.into());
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
        assert!(!cov_out.manifest_yaml.contains("-git-writer"));
        assert!(!cov_out.manifest_yaml.contains("forge-workspace-git-reader"));
        assert!(!cov_out.manifest_yaml.contains(".netrc"));
        assert!(!cov_out.manifest_yaml.contains("id_ed25519"));
        assert!(!cov_out.manifest_yaml.contains("140.82.112.0"));
    }

    // Installed workspace-control mounts verifier results read-only for automatic publish handoff
    // while keeping the untrusted smoke container isolated from verification results and DB socket.
    let proxy_overlay = root
        .join("src/resources/deploy/k8s/environments/mission-control/forge-agy-proxy-smoke.yaml");
    let proxy_out = render
        .run(HelmTemplateInput {
            release: "forge-agy-proxy-smoke".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![proxy_overlay.clone()],
            set_values: Default::default(),
            set_string_values: Default::default(),
        })
        .unwrap();
    let proxy_docs: Vec<Value> = parse_rendered_documents(&proxy_out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect();
    let control_git_pvc = proxy_docs
        .iter()
        .find(|d| {
            d["kind"] == "PersistentVolumeClaim"
                && d["metadata"]["name"] == "forge-agy-proxy-smoke-control-git"
        })
        .expect("missing forge-agy-proxy-smoke-control-git PVC");
    assert_eq!(
        control_git_pvc["metadata"]["annotations"]["helm.sh/resource-policy"],
        "keep"
    );
    assert_eq!(
        control_git_pvc["spec"]["accessModes"],
        json!(["ReadWriteOnce"])
    );
    assert_eq!(
        control_git_pvc["spec"]["storageClassName"],
        "forge-workspace-local"
    );
    assert_eq!(
        control_git_pvc["spec"]["resources"]["requests"]["storage"],
        "2Gi"
    );
    let proxy_deploy = proxy_docs
        .iter()
        .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == "forge-agy-proxy-smoke")
        .expect("missing forge-agy-proxy-smoke Deployment");
    let proxy_pod = &proxy_deploy["spec"]["template"]["spec"];
    let control = proxy_pod["containers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "workspace-control")
        .expect("missing workspace-control container");
    let smoke = proxy_pod["containers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "smoke")
        .expect("missing smoke container");
    assert!(control["env"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["name"] == "FORGE_VERIFICATION_RESULTS_DIR"
            && e["value"] == "/run/forge-verification-results"));
    assert!(control["env"].as_array().unwrap().iter().any(|e| e["name"]
        == "FORGE_CONTROL_GIT_DIR"
        && e["value"] == "/var/lib/forge-control-git"));
    assert!(control["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "workspace"
            && m["mountPath"] == "/workspace"
            && m["readOnly"] == true
            && m.get("subPath").is_none()));
    assert!(control["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "control-git"
            && m["mountPath"] == "/var/lib/forge-control-git"
            && m["readOnly"].as_bool() != Some(true)
            && m.get("subPath").is_none()));
    assert!(control["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "verification-results"
            && m["mountPath"] == "/run/forge-verification-results"
            && m["readOnly"] == true));
    assert!(smoke["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "workspace"
            && m["mountPath"] == "/workspace"
            && m["readOnly"] == true));
    assert!(smoke["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["name"] != "verification-results"
            && m["name"] != "database-socket"
            && m["name"] != "control-git"));
    for init_c in proxy_pod["initContainers"].as_array().unwrap() {
        assert!(init_c["volumeMounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["name"] != "control-git"));
    }
    assert!(proxy_pod["volumes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["name"] == "control-git"
            && v.get("emptyDir").is_none()
            && v["persistentVolumeClaim"]["claimName"] == "forge-agy-proxy-smoke-control-git"
            && v["persistentVolumeClaim"]["readOnly"].as_bool() != Some(true)));
    assert!(proxy_pod["volumes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["name"] == "verification-results"
            && v["hostPath"]["path"] == "/var/lib/forge-provisioning/delivery-ci-results"));
    for bad_path in [
        "relative/results",
        "/var/lib/../etc",
        "/mnt/data/forge-homelab",
    ] {
        let mut set_string = BTreeMap::new();
        set_string.insert(
            "proxyInfrastructure.verificationResultsPath".into(),
            bad_path.into(),
        );
        assert!(
            render
                .run(HelmTemplateInput {
                    release: "forge-agy-proxy-smoke".into(),
                    namespace: "cicd".into(),
                    chart_dir: "forge-runtime".into(),
                    values_files: vec![proxy_overlay.clone()],
                    set_values: Default::default(),
                    set_string_values: set_string,
                })
                .is_err(),
            "unsafe verificationResultsPath {bad_path} must fail Helm render"
        );
    }
}

#[test]
#[ignore = "requires the installed Helm client"]
fn github_observer_renders_tracked_deployment_paired_credentials_and_egress_policy() {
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
    let overlay = root
        .join("src/resources/deploy/k8s/environments/mission-control/forge-github-observer.yaml");
    let out = render
        .run(HelmTemplateInput {
            release: "forge-github-observer".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![overlay.clone()],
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
            .unwrap_or_else(|| panic!("missing rendered {kind}/{name}"))
    };

    // 1. Observer overlay selects /owned/latest (zero hardcoded commit SHAs or host release paths),
    //    and Helm renders ZERO Secret objects because setup-runner.sh is the sole credential owner.
    assert!(
        docs.iter().all(|d| d["kind"] != "Secret"),
        "forge-github-observer chart must NOT generate Secret objects (setup-runner.sh is sole owner)"
    );
    assert!(
        !out.manifest_yaml.contains("/opt/homelab-forge/releases/"),
        "observer must boot from /owned/latest, not a hardcoded host release path"
    );

    // 2. Deployment runs forge-github-observer confined from /owned/latest, read-only rootfs,
    //    zero inbound ports, zero database socket, zero workspace PVC, zero git-writer Secret,
    //    consuming the pre-provisioned forge-github-observer-credentials Secret.
    let deploy = get("Deployment", "forge-github-observer");
    let pod = &deploy["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(
        pod["nodeSelector"]["kubernetes.io/hostname"],
        "mission-control"
    );
    assert_eq!(pod["securityContext"]["runAsUser"], 10083);
    let inits = pod["initContainers"].as_array().unwrap();
    let stage = inits
        .iter()
        .find(|c| c["name"] == "stage-owned-release")
        .expect("observer must stage binary from /owned/latest");
    assert!(
        stage["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "/owned/latest/bin/forge-github-observer"),
        "observer must copy /owned/latest/bin/forge-github-observer"
    );
    assert!(inits
        .iter()
        .any(|c| c["name"] == "prepare-observer-credentials"));
    let container = &pod["containers"][0];
    assert_eq!(
        container["command"],
        json!(["/opt/forge/runtime/$(FORGE_ROLE)"])
    );
    assert!(container.get("ports").is_none());
    assert_eq!(
        container["readinessProbe"]["exec"]["command"],
        json!(["/usr/bin/test", "-f", "/run/forge-observer-state/ready"])
    );
    let env = container["env"].as_array().unwrap();
    for (k, expected) in [
        ("FORGE_ROLE", "github-observer"),
        ("FORGE_GITHUB_REPOSITORY", "roachmaster/homelab"),
        ("FORGE_PROJECT_ALIAS", "homelab"),
        ("FORGE_DISPATCH_BASE_URL", "http://192.168.4.162:18083"),
        (
            "FORGE_OBSERVER_TOKEN_FILE",
            "/opt/forge/private/github-observer.token",
        ),
        (
            "FORGE_OBSERVER_HMAC_FILE",
            "/opt/forge/private/github-observer.hmac",
        ),
        (
            "FORGE_OBSERVER_READY_FILE",
            "/run/forge-observer-state/ready",
        ),
    ] {
        assert!(
            env.iter().any(|e| e["name"] == k && e["value"] == expected),
            "missing env {k}={expected}"
        );
    }
    let vols = pod["volumes"].as_array().unwrap();
    assert!(vols.iter().any(|v| v["name"] == "owned-release"
        && v["persistentVolumeClaim"]["claimName"] == "forge-github-observer-owned"));
    assert!(vols.iter().any(|v| v["name"] == "global-release"
        && v["persistentVolumeClaim"]["claimName"] == "forge-release-binaries"
        && v["persistentVolumeClaim"]["readOnly"] == true));
    assert!(vols.iter().any(|v| v["name"] == "stager-distribution"
        && v["persistentVolumeClaim"]["claimName"] == "forge-release-binaries"
        && v["persistentVolumeClaim"]["readOnly"] == true));
    assert!(vols.iter().all(|v| v["name"] != "database-socket"));
    assert!(container["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "owned-release"
            && m["mountPath"] == "/owned"
            && m["readOnly"] == true));
    assert!(inits.iter().any(|c| c["name"] == "stage-service-stager"));
    let stager = pod["containers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "release-stager")
        .expect("observer overlay must enable the release-stager sidecar");
    assert_eq!(
        stager["command"],
        json!(["/run/forge-stager/forge-service-stager"])
    );
    assert_eq!(
        deploy["spec"]["template"]["metadata"]["labels"]["forge.thedevex.com/jetstream-client"],
        "true"
    );
    let mut secret_refs = pod_spec_secret_refs(pod);
    secret_refs.sort();
    assert_eq!(
        secret_refs,
        vec![
            "forge-github-observer-credentials".to_string(),
            "forge-jetstream-release-github-observer".to_string(),
            "forge-service-stager-dispatch".to_string(),
        ]
    );

    // 3. NetworkPolicy enforces zero ingress and bounded DNS + JetStream (stager) + GitHub 443 + runner egress,
    //    and cluster Service + Endpoints expose the Mission Control forwarder endpoint.
    let net = get("NetworkPolicy", "forge-github-observer-runtime");
    assert_eq!(net["spec"]["ingress"], json!([]));
    let egress = net["spec"]["egress"].as_array().unwrap();
    assert_eq!(egress.len(), 5);
    assert_eq!(
        egress[1]["to"][0]["podSelector"]["matchLabels"]["app.kubernetes.io/name"],
        "forge-jetstream"
    );
    assert_eq!(egress[1]["ports"][0]["port"], 4222);
    assert_eq!(egress[2]["to"][0]["ipBlock"]["cidr"], "140.82.112.0/20");
    assert_eq!(egress[3]["to"][0]["ipBlock"]["cidr"], "192.30.252.0/22");
    assert_eq!(egress[4]["to"][0]["ipBlock"]["cidr"], "192.168.4.162/32");
    assert_eq!(egress[4]["ports"][0]["port"], 18083);

    let svc = get("Service", "forge-runner-dispatch");
    assert_eq!(svc["spec"]["ports"][0]["port"], 18083);
    assert_eq!(svc["spec"]["ports"][0]["targetPort"], 18083);
    let ep = get("Endpoints", "forge-runner-dispatch");
    assert_eq!(ep["subsets"][0]["addresses"][0]["ip"], "192.168.4.162");
    assert_eq!(ep["subsets"][0]["ports"][0]["port"], 18083);

    // 4. Tracked host forwarder + sole-owner setup-runner.sh + firewall alignment.
    let runner_dir = root.join("src/resources/deploy/mission-control/agent-runner");
    let proxy_socket =
        fs::read_to_string(runner_dir.join("forge-agent-runner-dispatch-proxy.socket")).unwrap();
    assert!(proxy_socket.contains("ListenStream=192.168.4.162:18083"));
    let proxy_service =
        fs::read_to_string(runner_dir.join("forge-agent-runner-dispatch-proxy.service")).unwrap();
    assert!(proxy_service.contains("systemd-socket-proxyd"));
    assert!(proxy_service.contains("127.0.0.1:18083"));
    let setup_runner = fs::read_to_string(runner_dir.join("setup-runner.sh")).unwrap();
    assert!(setup_runner.contains("forge-github-observer-credentials"));
    assert!(setup_runner.contains("provision-git-writer-secrets.sh"));
    assert!(setup_runner.contains("forge-agent-runner-dispatch-proxy.socket"));
    let firewall = fs::read_to_string(
        root.join("src/resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml"),
    )
    .unwrap();
    assert!(firewall.contains("iifname \"cni0\" accept"));
    assert!(firewall.contains("18083"));

    // 5. Reject overly broad or private observer.githubCidrs at render time.
    for bad_cidr in ["0.0.0.0/0", "10.43.0.0/16", "192.168.4.0/24"] {
        let mut set_values = BTreeMap::new();
        set_values.insert("observer.githubCidrs[0]".into(), bad_cidr.to_string());
        assert!(
            render
                .run(HelmTemplateInput {
                    release: "forge-github-observer".into(),
                    namespace: "cicd".into(),
                    chart_dir: "forge-runtime".into(),
                    values_files: vec![overlay.clone()],
                    set_values,
                    set_string_values: Default::default(),
                })
                .is_err(),
            "unsafe observer.githubCidrs {bad_cidr} must fail Helm render"
        );
    }
}
