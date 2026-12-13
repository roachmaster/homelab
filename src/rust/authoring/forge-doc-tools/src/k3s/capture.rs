//! Capture allowlisted K3s cluster inventory fields through `kubectl` over
//! the injected `DocProcRequest` `IoClient` seam.

use super::report::{Claim, ClaimPhase, Deployment, Namespace, Phase, Pod, ResourceReport};
use crate::ports::{DocError, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const NAMESPACES_TEMPLATE: &str = r#"{{range .items}}{{.metadata.name}}{{"\n"}}{{end}}"#;
const DEPLOYMENTS_TEMPLATE: &str = concat!(
    r#"{{range .items}}{{.metadata.namespace}}{{"\t"}}{{.metadata.name}}{{"\t"}}"#,
    r#"{{.spec.replicas}}{{"\t"}}{{if .status.readyReplicas}}{{.status.readyReplicas}}"#,
    r#"{{else}}0{{end}}{{"\n"}}{{end}}"#,
);
const PODS_TEMPLATE: &str = concat!(
    r#"{{range .items}}{{.metadata.namespace}}{{"\t"}}{{.metadata.name}}{{"\t"}}"#,
    r#"{{if .status.phase}}{{.status.phase}}{{else}}Unknown{{end}}{{"\t"}}"#,
    r#"{{range .status.conditions}}{{if eq .type "Ready"}}{{.status}}{{end}}{{end}}{{"\t"}}"#,
    r#"{{range .metadata.ownerReferences}}{{if .controller}}{{.kind}}{{":"}}{{.name}}{{end}}{{end}}{{"\n"}}{{end}}"#,
);
const CLAIMS_TEMPLATE: &str = concat!(
    r#"{{range .items}}{{.metadata.namespace}}{{"\t"}}{{.metadata.name}}{{"\t"}}"#,
    r#"{{if .status.phase}}{{.status.phase}}{{else}}Unknown{{end}}{{"\n"}}{{end}}"#,
);
const CRONJOBS_TEMPLATE: &str =
    r#"{{range .items}}{{.metadata.namespace}}{{"\t"}}{{.metadata.name}}{{"\n"}}{{end}}"#;

pub(crate) fn now_utc_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_timestamp(secs)
}

pub(crate) fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let sod = unix_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;

    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn kubectl_rows<P>(
    process: &P,
    kubeconfig: &str,
    resource: &str,
    template: &str,
) -> Result<Vec<Vec<String>>, DocError>
where
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let resp = process.execute(DocProcRequest {
        program: "kubectl".into(),
        args: vec![
            "--kubeconfig".into(),
            kubeconfig.into(),
            "--request-timeout=15s".into(),
            "get".into(),
            resource.into(),
            "--all-namespaces".into(),
            "-o".into(),
            format!("go-template={template}"),
        ],
        env_overrides: BTreeMap::new(),
    })?;
    if resp.exit_code != 0 {
        return Err(DocError::Process(format!(
            "kubectl get {resource} failed with exit code {}",
            resp.exit_code
        )));
    }
    Ok(resp
        .stdout
        .lines()
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect())
}

fn parse_u32(value: &str, field: &str, resource: &str) -> Result<u32, DocError> {
    value.parse::<u32>().map_err(|_| {
        DocError::Validation(format!("K3s {resource} has invalid {field} count: {value}"))
    })
}

fn parse_claim_phase(value: &str) -> Result<ClaimPhase, DocError> {
    match value {
        "Bound" => Ok(ClaimPhase::Bound),
        "Pending" => Ok(ClaimPhase::Pending),
        "Lost" => Ok(ClaimPhase::Lost),
        "Unknown" => Ok(ClaimPhase::Unknown),
        other => Err(DocError::Validation(format!(
            "K3s persistentvolumeclaims has unknown phase: {other}"
        ))),
    }
}

fn parse_pod_phase(value: &str) -> Result<Phase, DocError> {
    match value {
        "Running" => Ok(Phase::Running),
        "Succeeded" => Ok(Phase::Succeeded),
        "Failed" => Ok(Phase::Failed),
        "Pending" => Ok(Phase::Pending),
        "Unknown" => Ok(Phase::Unknown),
        other => Err(DocError::Validation(format!(
            "K3s pods has unknown phase: {other}"
        ))),
    }
}

fn lookup_namespace<'a>(
    namespaces: &'a mut BTreeMap<String, Namespace>,
    namespace: &str,
    resource: &str,
) -> Result<&'a mut Namespace, DocError> {
    namespaces.get_mut(namespace).ok_or_else(|| {
        DocError::Validation(format!(
            "K3s {resource} references unknown namespace `{namespace}`"
        ))
    })
}

pub(crate) fn capture<P>(
    process: &P,
    kubeconfig: &Path,
    captured_at_utc: &str,
) -> Result<String, DocError>
where
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let kubeconfig_str = kubeconfig
        .to_str()
        .ok_or_else(|| DocError::Config("K3s kubeconfig path must be valid UTF-8".into()))?;

    let mut namespaces: BTreeMap<String, Namespace> = BTreeMap::new();
    for cols in kubectl_rows(process, kubeconfig_str, "namespaces", NAMESPACES_TEMPLATE)? {
        let [name] = cols.as_slice() else {
            return Err(DocError::Validation(
                "K3s namespaces row did not have 1 column".into(),
            ));
        };
        if namespaces.contains_key(name) {
            return Err(DocError::Validation(format!(
                "duplicate K3s namespace `{name}` in capture"
            )));
        }
        namespaces.insert(
            name.clone(),
            Namespace {
                name: name.clone(),
                deployments: Vec::new(),
                statefulsets: Vec::new(),
                pods: Vec::new(),
                claims: Vec::new(),
                cronjobs: Vec::new(),
            },
        );
    }

    for (resource, is_statefulset) in [("deployments.apps", false), ("statefulsets.apps", true)] {
        for cols in kubectl_rows(process, kubeconfig_str, resource, DEPLOYMENTS_TEMPLATE)? {
            let [namespace, name, desired, ready] = cols.as_slice() else {
                return Err(DocError::Validation(format!(
                    "K3s {resource} row did not have 4 columns"
                )));
            };
            let entry = Deployment {
                name: name.clone(),
                desired: parse_u32(desired, "desired", resource)?,
                ready: parse_u32(ready, "ready", resource)?,
            };
            let ns = lookup_namespace(&mut namespaces, namespace, resource)?;
            if is_statefulset {
                ns.statefulsets.push(entry);
            } else {
                ns.deployments.push(entry);
            }
        }
    }

    for cols in kubectl_rows(
        process,
        kubeconfig_str,
        "persistentvolumeclaims",
        CLAIMS_TEMPLATE,
    )? {
        let [namespace, name, phase] = cols.as_slice() else {
            return Err(DocError::Validation(
                "K3s persistentvolumeclaims row did not have 3 columns".into(),
            ));
        };
        let phase = parse_claim_phase(phase)?;
        let ns = lookup_namespace(&mut namespaces, namespace, "persistentvolumeclaims")?;
        ns.claims.push(Claim {
            name: name.clone(),
            phase,
        });
    }

    for cols in kubectl_rows(process, kubeconfig_str, "cronjobs.batch", CRONJOBS_TEMPLATE)? {
        let [namespace, name] = cols.as_slice() else {
            return Err(DocError::Validation(
                "K3s cronjobs.batch row did not have 2 columns".into(),
            ));
        };
        let ns = lookup_namespace(&mut namespaces, namespace, "cronjobs.batch")?;
        ns.cronjobs.push(name.clone());
    }

    for cols in kubectl_rows(process, kubeconfig_str, "pods", PODS_TEMPLATE)? {
        let [namespace, name, phase, ready, owner] = cols.as_slice() else {
            return Err(DocError::Validation(
                "K3s pods row did not have 5 columns".into(),
            ));
        };
        let phase = parse_pod_phase(phase)?;
        let controller_kind = if owner.is_empty() {
            None
        } else {
            Some(owner.split(':').next().unwrap_or("").to_owned())
        };
        let ns = lookup_namespace(&mut namespaces, namespace, "pods")?;
        ns.pods.push(Pod {
            name: name.clone(),
            phase,
            ready: ready == "True",
            controller_kind,
        });
    }

    for ns in namespaces.values_mut() {
        ns.deployments.sort_by(|a, b| a.name.cmp(&b.name));
        ns.statefulsets.sort_by(|a, b| a.name.cmp(&b.name));
        ns.pods.sort_by(|a, b| a.name.cmp(&b.name));
        ns.claims.sort_by(|a, b| a.name.cmp(&b.name));
        ns.cronjobs.sort();
    }

    let report = ResourceReport {
        schema_version: 1,
        captured_at_utc: captured_at_utc.to_owned(),
        namespaces: namespaces.into_values().collect(),
    };
    let mut json = serde_json::to_string_pretty(&report)
        .map_err(|e| DocError::Validation(format!("serialize K3s report: {e}")))?;
    json.push('\n');

    // Enforce the same validation invariants expected by k3s-diagram/components/dag.
    ResourceReport::parse(json.as_bytes())?;
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeKubectl {
        responses: BTreeMap<String, Result<DocProcResponse, DocError>>,
        recorded: RefCell<Vec<DocProcRequest>>,
    }

    impl FakeKubectl {
        fn new() -> Self {
            Self {
                responses: BTreeMap::new(),
                recorded: RefCell::new(Vec::new()),
            }
        }

        fn with_ok(mut self, resource: &str, stdout: &str) -> Self {
            self.responses.insert(
                resource.into(),
                Ok(DocProcResponse {
                    exit_code: 0,
                    stdout: stdout.into(),
                    stderr: String::new(),
                }),
            );
            self
        }

        fn with_exit(mut self, resource: &str, code: i32, stderr: &str) -> Self {
            self.responses.insert(
                resource.into(),
                Ok(DocProcResponse {
                    exit_code: code,
                    stdout: String::new(),
                    stderr: stderr.into(),
                }),
            );
            self
        }
    }

    impl IoClient for FakeKubectl {
        type Request = DocProcRequest;
        type Response = DocProcResponse;
        type Error = DocError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let resource = request.args.get(4).cloned().unwrap_or_default();
            self.recorded.borrow_mut().push(request);
            self.responses.get(&resource).cloned().unwrap_or_else(|| {
                Err(DocError::Process(format!("unexpected resource {resource}")))
            })
        }
    }

    #[test]
    fn format_utc_timestamp_handles_epoch_leap_days_and_sample_date() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_timestamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc_timestamp(1_709_251_199), "2024-02-29T23:59:59Z");
        assert_eq!(format_utc_timestamp(1_797_168_160), "2026-12-13T13:22:40Z");
    }

    #[test]
    fn capture_invokes_expected_kubectl_queries_and_emits_sorted_valid_report() {
        let proc = FakeKubectl::new()
            .with_ok("namespaces", "z-ns\na-ns\n")
            .with_ok("deployments.apps", "z-ns\tweb\t2\t1\nz-ns\tapi\t1\t1\n")
            .with_ok("statefulsets.apps", "z-ns\tbroker\t1\t1\n")
            .with_ok(
                "persistentvolumeclaims",
                "z-ns\tdata-b\tBound\nz-ns\tdata-a\tPending\n",
            )
            .with_ok("cronjobs.batch", "z-ns\tz-job\nz-ns\ta-job\n")
            .with_ok(
                "pods",
                concat!(
                    "z-ns\tstandalone\tRunning\tTrue\t\n",
                    "z-ns\tapi-1\tRunning\tFalse\tReplicaSet:api-abc\n",
                    "z-ns\tjob-1\tSucceeded\t\tJob:nightly\n",
                ),
            );

        let json = capture(
            &proc,
            Path::new("/home/op/.kube/mission-control.yaml"),
            "2026-12-13T13:22:40Z",
        )
        .unwrap();

        let recorded = proc.recorded.borrow();
        assert_eq!(recorded.len(), 6);
        let resources: Vec<&str> = recorded.iter().map(|r| r.args[4].as_str()).collect();
        assert_eq!(
            resources,
            vec![
                "namespaces",
                "deployments.apps",
                "statefulsets.apps",
                "persistentvolumeclaims",
                "cronjobs.batch",
                "pods",
            ]
        );
        for req in recorded.iter() {
            assert_eq!(req.program, "kubectl");
            assert_eq!(req.args[0], "--kubeconfig");
            assert_eq!(req.args[1], "/home/op/.kube/mission-control.yaml");
            assert_eq!(req.args[2], "--request-timeout=15s");
            assert_eq!(req.args[3], "get");
            assert_eq!(req.args[5], "--all-namespaces");
            assert_eq!(req.args[6], "-o");
            assert!(req.args[7].starts_with("go-template="));
        }

        // Verify exact serialized JSON format (2-space indent + trailing newline)
        // and round-trip through the diagram renderer.
        assert!(json.ends_with('\n'));
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["captured_at_utc"], "2026-12-13T13:22:40Z");
        let namespaces = parsed["namespaces"].as_array().unwrap();
        assert_eq!(namespaces.len(), 2);
        assert_eq!(namespaces[0]["name"], "a-ns");
        assert_eq!(namespaces[1]["name"], "z-ns");
        assert_eq!(namespaces[1]["deployments"][0]["name"], "api");
        assert_eq!(namespaces[1]["deployments"][1]["name"], "web");
        assert_eq!(namespaces[1]["deployments"][1]["desired"], 2);
        assert_eq!(namespaces[1]["deployments"][1]["ready"], 1);
        assert_eq!(namespaces[1]["statefulsets"][0]["name"], "broker");
        assert_eq!(namespaces[1]["claims"][0]["name"], "data-a");
        assert_eq!(namespaces[1]["claims"][0]["phase"], "Pending");
        assert_eq!(namespaces[1]["claims"][1]["name"], "data-b");
        assert_eq!(namespaces[1]["claims"][1]["phase"], "Bound");
        assert_eq!(
            namespaces[1]["cronjobs"],
            serde_json::json!(["a-job", "z-job"])
        );
        assert_eq!(namespaces[1]["pods"][0]["name"], "api-1");
        assert_eq!(namespaces[1]["pods"][0]["ready"], false);
        assert_eq!(namespaces[1]["pods"][0]["controller_kind"], "ReplicaSet");
        assert_eq!(namespaces[1]["pods"][1]["name"], "job-1");
        assert_eq!(namespaces[1]["pods"][1]["phase"], "Succeeded");
        assert_eq!(namespaces[1]["pods"][1]["controller_kind"], "Job");
        assert_eq!(namespaces[1]["pods"][2]["name"], "standalone");
        assert_eq!(namespaces[1]["pods"][2]["ready"], true);
        assert!(namespaces[1]["pods"][2]["controller_kind"].is_null());

        let svg = crate::k3s::render(json.as_bytes()).unwrap();
        assert!(svg.contains("Captured 2026-12-13T13:22:40Z"));
        assert!(svg.contains("standalone · OTHER POD"));
    }

    #[test]
    fn capture_fails_on_kubectl_error_unknown_namespace_or_malformed_row() {
        let failing = FakeKubectl::new().with_exit("namespaces", 1, "connection refused");
        let err = capture(&failing, Path::new("/k.yaml"), "2026-12-13T13:22:40Z").unwrap_err();
        assert!(matches!(err, DocError::Process(_)));

        let unknown_ns = FakeKubectl::new()
            .with_ok("namespaces", "cicd\n")
            .with_ok("deployments.apps", "ghost\tapp\t1\t1\n");
        let err = capture(&unknown_ns, Path::new("/k.yaml"), "2026-12-13T13:22:40Z").unwrap_err();
        assert!(matches!(err, DocError::Validation(_)));

        let bad_count = FakeKubectl::new()
            .with_ok("namespaces", "cicd\n")
            .with_ok("deployments.apps", "cicd\tapp\tnot-an-int\t1\n");
        let err = capture(&bad_count, Path::new("/k.yaml"), "2026-12-13T13:22:40Z").unwrap_err();
        assert!(matches!(err, DocError::Validation(_)));

        let bad_cols = FakeKubectl::new()
            .with_ok("namespaces", "cicd\n")
            .with_ok("deployments.apps", "")
            .with_ok("statefulsets.apps", "")
            .with_ok("persistentvolumeclaims", "")
            .with_ok("cronjobs.batch", "")
            .with_ok("pods", "cicd\tonly-two-cols\n");
        let err = capture(&bad_cols, Path::new("/k.yaml"), "2026-12-13T13:22:40Z").unwrap_err();
        assert!(matches!(err, DocError::Validation(_)));
    }
}
