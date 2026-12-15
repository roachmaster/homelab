//! Offline unit and component tests for `forge_k8s::pod_gc`.

use super::api::{build_list_pods_path, percent_encode_query_value};
use super::reaper::extract_list_continue_token;
use super::{
    parse_namespace_pods_json, parse_rfc3339_unix_secs, validate_pod_name, MemoryPodGcKubeClient,
    ObservedPod, PodGcConfig, PodGcInput, PodGcKubeRequest, PodGcPhase, PodGcTask,
    DEFAULT_LIST_PAGE_LIMIT, LABEL_WORKSPACE_LEASE,
};
use crate::error::K8sError;
use forge_core::task::Task;
use serde_json::json;

fn pod(
    namespace: &str,
    name: &str,
    phase: PodGcPhase,
    ref_ts: Option<u64>,
    is_terminating: bool,
    has_workspace_lease: bool,
) -> ObservedPod {
    ObservedPod {
        namespace: namespace.to_string(),
        name: name.to_string(),
        uid: format!("uid-{namespace}-{name}"),
        phase,
        reference_unix_secs: ref_ts,
        is_terminating,
        has_workspace_lease,
    }
}

#[test]
fn rfc3339_parser_handles_utc_fractional_offsets_and_rejects_malformed_dates() {
    assert_eq!(parse_rfc3339_unix_secs("1970-01-01T00:00:00Z").unwrap(), 0);
    assert_eq!(
        parse_rfc3339_unix_secs("2026-12-09T20:00:00Z").unwrap(),
        1_796_846_400
    );
    assert_eq!(
        parse_rfc3339_unix_secs("2026-12-09T20:00:00.987654Z").unwrap(),
        1_796_846_400
    );
    assert_eq!(
        parse_rfc3339_unix_secs("2026-12-09T12:00:00-08:00").unwrap(),
        1_796_846_400
    );
    assert_eq!(
        parse_rfc3339_unix_secs("2024-02-29T00:00:00Z").unwrap(),
        1_709_164_800
    );

    for bad in [
        "",
        "2026-12-09 20:00:00Z",
        "2026-13-09T20:00:00Z",
        "2026-02-29T00:00:00Z",
        "2026-12-09T25:00:00Z",
        "2026-12-09T20:00:00.Z",
        "1969-12-31T23:59:59Z",
    ] {
        assert!(
            parse_rfc3339_unix_secs(bad).is_err(),
            "expected error for `{bad}`"
        );
    }
}

#[test]
fn config_and_pod_name_validation_fail_closed_on_invalid_inputs() {
    let default_cfg = PodGcConfig::default();
    assert!(default_cfg.validate().is_ok());

    let mut bad_http = default_cfg.clone();
    bad_http.api_server_url = "http://kubernetes.default.svc".into();
    assert!(matches!(bad_http.validate(), Err(K8sError::Validation(_))));

    let mut dup_ns = default_cfg.clone();
    dup_ns.namespaces = vec!["cicd".into(), "cicd".into()];
    assert!(matches!(dup_ns.validate(), Err(K8sError::Validation(_))));

    let mut short_lease = default_cfg.clone();
    short_lease.workspace_writer_min_age_secs = 1200;
    assert!(matches!(
        short_lease.validate(),
        Err(K8sError::Validation(_))
    ));

    assert!(validate_pod_name("forge-agy-proxy-smoke-5d7b8c9f4-x2k9m").is_ok());
    assert!(validate_pod_name("coredns.kube-system.1").is_ok());
    for bad_name in ["", "-bad", "UpperCase", "pod..escape", "pod/name", "a?b=1"] {
        assert!(validate_pod_name(bad_name).is_err());
    }
}

#[test]
fn pod_list_parser_prefers_latest_terminated_timestamp_and_detects_leases() {
    let payload = json!({
        "apiVersion": "v1",
        "kind": "PodList",
        "items": [
            {
                "metadata": {
                    "name": "stale-init-err",
                    "namespace": "cicd",
                    "uid": "u-1",
                    "creationTimestamp": "2026-12-08T01:00:00Z"
                },
                "status": {
                    "phase": "Failed",
                    "initContainerStatuses": [
                        {"state": {"terminated": {"finishedAt": "2026-12-08T01:05:00Z"}}}
                    ]
                }
            },
            {
                "metadata": {
                    "name": "writer-job-pod",
                    "namespace": "cicd",
                    "uid": "u-2",
                    "creationTimestamp": "2026-12-09T19:00:00Z",
                    "labels": {
                        LABEL_WORKSPACE_LEASE: "lease-42"
                    }
                },
                "status": {
                    "phase": "Succeeded",
                    "containerStatuses": [
                        {"state": {"terminated": {"finishedAt": "2026-12-09T19:10:00Z"}}}
                    ]
                }
            },
            {
                "metadata": {
                    "name": "foreign-ns-pod",
                    "namespace": "default",
                    "uid": "u-3",
                    "creationTimestamp": "2026-12-08T00:00:00Z"
                },
                "status": {"phase": "Failed"}
            }
        ]
    });

    let parsed = parse_namespace_pods_json(&payload.to_string(), "cicd").unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].name, "stale-init-err");
    assert_eq!(parsed[0].phase, PodGcPhase::Failed);
    assert_eq!(
        parsed[0].reference_unix_secs,
        Some(parse_rfc3339_unix_secs("2026-12-08T01:05:00Z").unwrap())
    );
    assert!(!parsed[0].has_workspace_lease);

    assert_eq!(parsed[1].name, "writer-job-pod");
    assert_eq!(parsed[1].phase, PodGcPhase::Succeeded);
    assert!(parsed[1].has_workspace_lease);
}

#[test]
fn reaper_deletes_only_aged_terminal_pods_and_protects_active_or_leased_pods() {
    let now = 1_800_000_000u64;
    let client = MemoryPodGcKubeClient::new();
    client.seed_namespace(
        "cicd",
        vec![
            pod(
                "cicd",
                "running-workbench",
                PodGcPhase::Running,
                Some(now - 86_400),
                false,
                false,
            ),
            pod(
                "cicd",
                "pending-job",
                PodGcPhase::Pending,
                Some(now - 86_400),
                false,
                false,
            ),
            pod(
                "cicd",
                "unknown-pod",
                PodGcPhase::Unknown,
                Some(now - 86_400),
                false,
                false,
            ),
            pod(
                "cicd",
                "terminating-failed",
                PodGcPhase::Failed,
                Some(now - 7200),
                true,
                false,
            ),
            pod(
                "cicd",
                "young-failed",
                PodGcPhase::Failed,
                Some(now - 900),
                false,
                false,
            ),
            pod(
                "cicd",
                "young-succeeded",
                PodGcPhase::Succeeded,
                Some(now - 2400),
                false,
                false,
            ),
            pod(
                "cicd",
                "leased-writer-young",
                PodGcPhase::Succeeded,
                Some(now - 5400),
                false,
                true,
            ),
            pod(
                "cicd",
                "leased-writer-aged",
                PodGcPhase::Succeeded,
                Some(now - 9000),
                false,
                true,
            ),
            pod(
                "cicd",
                "old-init-unknown",
                PodGcPhase::Failed,
                Some(now - 100_000),
                false,
                false,
            ),
        ],
    );
    client.seed_namespace(
        "database",
        vec![pod(
            "database",
            "old-provision-hook",
            PodGcPhase::Succeeded,
            Some(now - 14_400),
            false,
            false,
        )],
    );

    let cfg = PodGcConfig {
        namespaces: vec!["cicd".into(), "database".into()],
        max_deletes_per_run: 2,
        ..PodGcConfig::default()
    };
    let task = PodGcTask::new(cfg, client.clone()).unwrap();
    let report = task.run(PodGcInput { now_unix_secs: now }).unwrap();

    assert_eq!(report.scanned_pods, 10);
    assert_eq!(report.active_skipped, 4);
    assert_eq!(report.young_skipped, 2);
    assert_eq!(report.writer_lease_protected, 1);
    assert_eq!(report.cap_deferred, 1);
    assert_eq!(report.candidates.len(), 2);
    // Oldest two eligible pods (100_000s and 14_400s) reaped first; 9000s deferred by cap.
    assert_eq!(report.candidates[0].name, "old-init-unknown");
    assert!(report.candidates[0].deleted);
    assert_eq!(report.candidates[1].name, "old-provision-hook");
    assert!(report.candidates[1].deleted);

    let deletes: Vec<_> = client
        .recorded_requests()
        .into_iter()
        .filter(|r| matches!(r, PodGcKubeRequest::DeletePod { .. }))
        .collect();
    assert_eq!(deletes.len(), 2);
}

#[test]
fn dry_run_identifies_candidates_without_issuing_delete_requests() {
    let now = 1_800_000_000u64;
    let client = MemoryPodGcKubeClient::new();
    client.seed_namespace(
        "cicd",
        vec![pod(
            "cicd",
            "err-image-never-pull-old",
            PodGcPhase::Failed,
            Some(now - 10_000),
            false,
            false,
        )],
    );

    let cfg = PodGcConfig {
        namespaces: vec!["cicd".into()],
        dry_run: true,
        ..PodGcConfig::default()
    };
    let task = PodGcTask::new(cfg, client.clone()).unwrap();
    let report = task.run(PodGcInput { now_unix_secs: now }).unwrap();

    assert!(report.dry_run);
    assert_eq!(report.candidates.len(), 1);
    assert!(!report.candidates[0].deleted);
    assert!(client
        .recorded_requests()
        .iter()
        .all(|r| !matches!(r, PodGcKubeRequest::DeletePod { .. })));
}

#[test]
fn list_pagination_config_query_encoding_and_continue_token_extraction() {
    let default_cfg = PodGcConfig::default();
    assert_eq!(default_cfg.list_page_limit, DEFAULT_LIST_PAGE_LIMIT);
    assert_eq!(default_cfg.list_page_limit, 50);

    let mut zero_limit = default_cfg.clone();
    zero_limit.list_page_limit = 0;
    assert!(matches!(
        zero_limit.validate(),
        Err(K8sError::Validation(_))
    ));

    let mut huge_limit = default_cfg.clone();
    huge_limit.list_page_limit = 501;
    assert!(matches!(
        huge_limit.validate(),
        Err(K8sError::Validation(_))
    ));

    let mut max_limit = default_cfg.clone();
    max_limit.list_page_limit = 500;
    assert!(max_limit.validate().is_ok());

    assert_eq!(
        percent_encode_query_value("abc-123_4.5~+/="),
        "abc-123_4.5~%2B%2F%3D"
    );
    assert_eq!(
        build_list_pods_path("mission-control", 50, None),
        "/api/v1/namespaces/mission-control/pods?fieldSelector=status.phase%21%3DRunning%2Cstatus.phase%21%3DPending&limit=50"
    );
    assert_eq!(
        build_list_pods_path("mission-control", 50, Some("tok+a/b=")),
        "/api/v1/namespaces/mission-control/pods?fieldSelector=status.phase%21%3DRunning%2Cstatus.phase%21%3DPending&limit=50&continue=tok%2Ba%2Fb%3D"
    );
    assert_eq!(
        build_list_pods_path("mission-control", 50, Some("")),
        build_list_pods_path("mission-control", 50, None)
    );

    assert_eq!(extract_list_continue_token(&json!({"items": []})), None);
    assert_eq!(
        extract_list_continue_token(&json!({"metadata": {"continue": ""}, "items": []})),
        None
    );
    assert_eq!(
        extract_list_continue_token(&json!({"metadata": {"continue": "   "}, "items": []})),
        None
    );
    assert_eq!(
        extract_list_continue_token(
            &json!({"metadata": {"continue": "eyJydiI6MX0="}, "items": []})
        ),
        Some("eyJydiI6MX0=".to_string())
    );
}
