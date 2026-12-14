//! Q17 Slice 4 behavioral tests for `forge-ci-common`:
//! - `events::records`: `JenkinsEventEmit`, `JenkinsEventRecord`, `JenkinsDeliveryRecord`, `ConsumptionReceipt`
//! - `events::validate`: owner, actor, job_name, delivery/correlation IDs, SHAs, bounded text,
//!   error sanitization, origin & build URL parsing/matching, UTC ISO-8601 parsing/formatting
//! - `events::types`: `coerce_event_kind`
//! - `pipeline_policy`: `AffectedMainBuild::Compile::repository_tool_args` and serde round-trip

use forge_ci_common::events::{
    canonical_json_bytes, coerce_event_kind, parse_utc_timestamp, sanitize_error_message,
    sanitize_error_message_fallback, sha256_canonical, utc_now_iso, validate_actor,
    validate_bounded_text, validate_bounded_text_mode, validate_build_url, validate_commit_sha,
    validate_correlation_id, validate_delivery_id, validate_identifier, validate_int_range,
    validate_job_name, validate_origin, validate_owner, validate_sha256, ConsumptionReceipt,
    JenkinsBuildResult, JenkinsDeliveryRecord, JenkinsEventEmit, JenkinsEventEmitParams,
    JenkinsEventKind, JenkinsEventRecord, JenkinsStageStatus, MAX_ERROR_BYTES,
};
use forge_ci_common::pipeline_policy::{plan_pipeline, AffectedMainBuild, PipelineScope};
use serde_json::json;

fn valid_sha1() -> String {
    "a".repeat(40)
}

fn valid_sha256() -> String {
    "0123456789abcdef".repeat(4)
}

fn valid_uuid() -> String {
    "12345678-1234-4abc-8def-0123456789ab".to_string()
}

fn base_stage_completed_params() -> JenkinsEventEmitParams {
    JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "mc-native".into(),
        job_name: "forge/homelab-ci".into(),
        delivery_id: "deliv:2026-01:42".into(),
        event_kind: "stage_completed".into(),
        occurred_at: "2026-06-15T12:00:10.500Z".into(),
        summary: "Stage passed".into(),
        build_number: Some(42),
        queue_id: Some(7),
        commit_sha: Some(valid_sha1()),
        branch: Some("feature/agy".into()),
        build_result: None,
        stage_name: Some("unit-tests".into()),
        stage_status: Some("success".into()),
        duration_ms: Some(1500),
        build_url: Some("https://ci.example.test/job/homelab/42/".into()),
        correlation_id: Some("corr-42".into()),
        actor: Some("worker:forge-ci-01".into()),
        backfilled: true,
        reconciled: false,
        completion_time_estimated: true,
        started_at: Some("2026-06-15T12:00:00Z".into()),
        action_id: Some(valid_uuid()),
        branch_scope: Some("branch/feature-agy".into()),
    }
}

#[test]
fn jenkins_event_emit_validates_all_kinds_payload_roundtrip_and_wire_projection() {
    // 1. stage_completed with full optional metadata + from_payload round-trip
    let emit = JenkinsEventEmit::create(base_stage_completed_params()).expect("valid stage_completed");
    assert_eq!(emit.event_kind, JenkinsEventKind::StageCompleted);
    assert_eq!(emit.observation_key(), "build:42");
    assert_eq!(emit.occurred_at, "2026-06-15T12:00:10.500000Z");
    assert_eq!(emit.started_at.as_deref(), Some("2026-06-15T12:00:00Z"));

    let semantic = emit.semantic_payload();
    assert_eq!(semantic["action_id"], json!(valid_uuid()));
    assert_eq!(semantic["branch_scope"], json!("branch/feature-agy"));
    assert_eq!(semantic["stage_status"], json!("success"));

    let digest = emit.payload_sha256();
    assert_eq!(digest.len(), 64);
    assert_eq!(digest, sha256_canonical(&semantic));

    let rebuilt = JenkinsEventEmit::from_payload(&semantic).expect("from_payload roundtrip");
    assert_eq!(rebuilt, emit);

    let wire = emit.to_wire_dict("req-99");
    assert_eq!(wire["kind"], json!("jenkins_event_emit"));
    assert_eq!(wire["request_id"], json!("req-99"));
    assert_eq!(wire["backfilled"], json!(true));
    assert_eq!(wire["reconciled"], json!(false));
    assert_eq!(wire["completion_time_estimated"], json!(true));
    assert_eq!(wire["branch_scope"], json!("branch/feature-agy"));
    assert!(wire.get("build_result").is_none());

    // 2. build_queued (uses queue observation key)
    let mut queued = JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "mc-native".into(),
        job_name: "homelab".into(),
        delivery_id: "deliv-q1".into(),
        event_kind: "build_queued".into(),
        occurred_at: "2026-06-15T12:00:00Z".into(),
        summary: "Queued".into(),
        queue_id: Some(99),
        branch_scope: Some("main".into()),
        ..Default::default()
    };
    let q_emit = JenkinsEventEmit::create(queued.clone()).expect("build_queued");
    assert_eq!(q_emit.observation_key(), "queue:99");
    // Single-char branch slug is accepted; detached is accepted
    queued.branch_scope = Some("branch/a".into());
    assert!(JenkinsEventEmit::create(queued.clone()).is_ok());
    queued.branch_scope = Some("detached".into());
    assert!(JenkinsEventEmit::create(queued.clone()).is_ok());

    // 3. build_started
    let started = JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "mc-native".into(),
        job_name: "homelab".into(),
        delivery_id: "deliv-s1".into(),
        event_kind: "build_started".into(),
        occurred_at: "2026-06-15T12:00:01Z".into(),
        summary: "Started".into(),
        build_number: Some(12),
        ..Default::default()
    };
    assert_eq!(
        JenkinsEventEmit::create(started).expect("build_started").event_kind,
        JenkinsEventKind::BuildStarted
    );

    // 4. build_completed
    let completed = JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "mc-native".into(),
        job_name: "homelab".into(),
        delivery_id: "deliv-c1".into(),
        event_kind: "build_completed".into(),
        occurred_at: "2026-06-15T12:00:05Z".into(),
        summary: "Completed".into(),
        build_number: Some(12),
        build_result: Some("success".into()),
        ..Default::default()
    };
    let c_emit = JenkinsEventEmit::create(completed).expect("build_completed");
    assert_eq!(c_emit.build_result, Some(JenkinsBuildResult::Success));

    // 5. stage_started
    let st_start = JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "mc-native".into(),
        job_name: "homelab".into(),
        delivery_id: "deliv-ss1".into(),
        event_kind: "stage_started".into(),
        occurred_at: "2026-06-15T12:00:02Z".into(),
        summary: "Stage started".into(),
        build_number: Some(12),
        stage_name: Some("build".into()),
        ..Default::default()
    };
    assert_eq!(
        JenkinsEventEmit::create(st_start).expect("stage_started").event_kind,
        JenkinsEventKind::StageStarted
    );
}

#[test]
fn jenkins_event_emit_rejects_every_field_and_kind_invariant_violation() {
    // Bad action_id
    let mut p = base_stage_completed_params();
    p.action_id = Some("not-a-uuid".into());
    assert!(JenkinsEventEmit::create(p).unwrap_err().contains("action_id"));

    // Bad branch_scope variants (no prefix, dotdot, empty slug, bad start, bad end, too long)
    for bad in [
        "feature/foo",
        "branch/a..b",
        "branch/",
        "branch/-bad",
        "branch/bad-",
        &format!("branch/{}", "a".repeat(59)),
    ] {
        let mut p = base_stage_completed_params();
        p.branch_scope = Some(bad.into());
        assert!(
            JenkinsEventEmit::create(p).unwrap_err().contains("branch_scope"),
            "expected rejection for {bad}"
        );
    }

    // completion_time_estimated only on stage_completed
    let mut p = base_stage_completed_params();
    p.event_kind = "build_started".into();
    p.stage_name = None;
    p.stage_status = None;
    assert!(JenkinsEventEmit::create(p)
        .unwrap_err()
        .contains("completion_time_estimated"));

    // started_at requires completion_time_estimated
    let mut p = base_stage_completed_params();
    p.completion_time_estimated = false;
    assert!(JenkinsEventEmit::create(p)
        .unwrap_err()
        .contains("started_at requires"));

    // started_at after occurred_at
    let mut p = base_stage_completed_params();
    p.started_at = Some("2026-06-15T12:05:00Z".into());
    assert!(JenkinsEventEmit::create(p)
        .unwrap_err()
        .contains("must not be after"));

    // Kind-specific structural violations
    let mut q_bad = base_stage_completed_params();
    q_bad.event_kind = "build_queued".into();
    q_bad.completion_time_estimated = false;
    q_bad.started_at = None;
    assert!(JenkinsEventEmit::create(q_bad)
        .unwrap_err()
        .contains("build_queued"));

    let mut s_bad = base_stage_completed_params();
    s_bad.event_kind = "build_started".into();
    s_bad.completion_time_estimated = false;
    s_bad.started_at = None;
    assert!(JenkinsEventEmit::create(s_bad)
        .unwrap_err()
        .contains("build_started"));

    let mut c_bad = base_stage_completed_params();
    c_bad.event_kind = "build_completed".into();
    c_bad.completion_time_estimated = false;
    c_bad.started_at = None;
    assert!(JenkinsEventEmit::create(c_bad)
        .unwrap_err()
        .contains("build_completed"));

    let mut ss_bad = base_stage_completed_params();
    ss_bad.event_kind = "stage_started".into();
    ss_bad.completion_time_estimated = false;
    ss_bad.started_at = None;
    assert!(JenkinsEventEmit::create(ss_bad)
        .unwrap_err()
        .contains("stage_started"));

    let mut sc_bad = base_stage_completed_params();
    sc_bad.stage_status = None;
    assert!(JenkinsEventEmit::create(sc_bad)
        .unwrap_err()
        .contains("stage_completed"));

    // Out-of-range duration and bad build_url
    let mut dur_bad = base_stage_completed_params();
    dur_bad.duration_ms = Some(-1);
    assert!(JenkinsEventEmit::create(dur_bad)
        .unwrap_err()
        .contains("duration_ms"));

    let mut url_bad = base_stage_completed_params();
    url_bad.build_url = Some("http://ci.example.test/42".into());
    assert!(JenkinsEventEmit::create(url_bad).is_err());

    // coerce_event_kind
    assert_eq!(coerce_event_kind("build_queued").unwrap(), JenkinsEventKind::BuildQueued);
    assert!(coerce_event_kind("bogus_kind").is_err());
}

#[test]
fn event_record_delivery_projection_and_consumption_receipt_enforce_contracts() {
    let rec = JenkinsEventRecord {
        event_id: valid_uuid(),
        owner_id: "owner-1".into(),
        project_alias: "homelab".into(),
        sequence: 11,
        jenkins_instance: "mc-native".into(),
        job_name: "homelab/ci".into(),
        delivery_id: "d-11".into(),
        event_kind: JenkinsEventKind::BuildQueued,
        occurred_at: "2026-06-15T12:00:00Z".into(),
        received_at: "2026-06-15T12:00:01Z".into(),
        summary: "Queued".into(),
        payload_sha256: valid_sha256(),
        build_number: None,
        queue_id: Some(55),
        commit_sha: Some(valid_sha1()),
        branch: Some("main".into()),
        build_result: None,
        stage_name: None,
        stage_status: Some(JenkinsStageStatus::Success),
        duration_ms: Some(10),
        build_url: Some("https://ci.example.test/55".into()),
        correlation_id: Some("corr-55".into()),
        actor: Some("worker:w1".into()),
        backfilled: false,
        reconciled: true,
        completion_time_estimated: false,
        started_at: None,
        action_id: Some(valid_uuid()),
        branch_scope: Some("main".into()),
    };
    assert_eq!(rec.observation_key(), "queue:55");
    let d = rec.to_dict();
    assert_eq!(d["event_id"], json!(valid_uuid()));
    assert_eq!(d["action_id"], json!(valid_uuid()));
    assert_eq!(d["branch_scope"], json!("main"));
    assert_eq!(d["stage_status"], json!("success"));
    assert!(d.get("owner_id").is_none());

    let mut rec_build = rec.clone();
    rec_build.build_number = Some(88);
    rec_build.action_id = None;
    rec_build.branch_scope = None;
    assert_eq!(rec_build.observation_key(), "build:88");
    let d2 = rec_build.to_dict();
    assert!(d2.get("action_id").is_none());
    assert!(d2.get("branch_scope").is_none());

    let delivery = JenkinsDeliveryRecord {
        delivery_row_id: valid_uuid(),
        event_id: valid_uuid(),
        owner_id: "owner-1".into(),
        project_alias: "homelab".into(),
        event_sequence: 11,
        consumer_name: "portal".into(),
        status: "leased".into(),
        attempt_count: 1,
        max_attempts: 5,
        next_attempt_at: "2026-06-15T12:01:00Z".into(),
        created_at: "2026-06-15T12:00:00Z".into(),
        updated_at: "2026-06-15T12:00:05Z".into(),
        worker_id: Some("w1".into()),
        lease_token: Some("secret-internal-lease-token".into()),
        lease_expires_at: Some("2026-06-15T12:02:00Z".into()),
        last_error: None,
        receipt_digest: Some(valid_sha256()),
        consumed_at: None,
    };
    let pub_dict = delivery.to_public_dict();
    assert_eq!(pub_dict["consumer_name"], json!("portal"));
    assert_eq!(pub_dict["attempt_count"], json!(1));
    assert!(pub_dict.get("lease_token").is_none());
    assert!(pub_dict.get("owner_id").is_none());

    // ConsumptionReceipt::create
    let receipt = ConsumptionReceipt::create(
        "portal-consumer",
        &valid_uuid(),
        &valid_sha256(),
        Some("build:42"),
    )
    .expect("valid receipt");
    assert_eq!(receipt.observation_key.as_deref(), Some("build:42"));
    assert!(ConsumptionReceipt::create("bad space", &valid_uuid(), &valid_sha256(), None).is_err());
    assert!(ConsumptionReceipt::create("portal", "not-uuid", &valid_sha256(), None).is_err());
    assert!(ConsumptionReceipt::create("portal", &valid_uuid(), "short", None).is_err());
    assert!(ConsumptionReceipt::create("portal", &valid_uuid(), &valid_sha256(), Some("   ")).is_err());
}

#[test]
fn event_validators_cover_identifiers_urls_sanitization_and_timestamps() {
    // canonical_json_bytes & identifier
    assert_eq!(canonical_json_bytes(&json!({"b": 1, "a": 2})), br#"{"a":2,"b":1}"#);
    assert_eq!(validate_identifier("ok_1.2-a", "alias").unwrap(), "ok_1.2-a");
    assert!(validate_identifier("bad/slash", "alias").is_err());

    // owner & actor
    assert_eq!(validate_owner("Mission Control").unwrap(), "Mission Control");
    assert!(validate_owner("   ").is_err());
    assert!(validate_owner("bad\x07bell").is_err());
    assert_eq!(validate_actor("worker:ci-1").unwrap(), "worker:ci-1");
    assert!(validate_actor("missing_colon").is_err());
    assert!(validate_actor("UPPER:id").is_err());
    assert!(validate_actor("worker:bad/id").is_err());

    // job_name
    assert_eq!(validate_job_name("team/homelab-ci").unwrap(), "team/homelab-ci");
    assert!(validate_job_name("bad job").is_err());
    assert!(validate_job_name("/leading").is_err());
    assert!(validate_job_name("trailing/").is_err());
    assert!(validate_job_name("a//b").is_err());
    assert!(validate_job_name("a/../b").is_err());
    assert!(validate_job_name("a/./b").is_err());

    // delivery_id, correlation_id, shas, int_range
    assert_eq!(validate_delivery_id("deliv:1_2-3.4").unwrap(), "deliv:1_2-3.4");
    assert!(validate_delivery_id("bad space").is_err());
    assert_eq!(validate_correlation_id("corr:9").unwrap(), "corr:9");
    assert!(validate_correlation_id("").is_err());
    assert_eq!(validate_commit_sha(&valid_sha1()).unwrap(), valid_sha1());
    assert!(validate_commit_sha("UPPERCASE").is_err());
    assert_eq!(validate_sha256(&valid_sha256(), "digest").unwrap(), valid_sha256());
    assert!(validate_sha256("xyz", "digest").is_err());
    assert_eq!(validate_int_range(5, 1, 10, "n").unwrap(), 5);
    assert!(validate_int_range(11, 1, 10, "n").is_err());

    // bounded text & error sanitization (including control chars and UTF-8 boundary truncation)
    assert_eq!(validate_bounded_text_mode("", 16, "note", true).unwrap(), "");
    assert!(validate_bounded_text("   ", 16, "note").is_err());
    assert!(validate_bounded_text("12345", 4, "note").is_err());
    assert!(validate_bounded_text("hi\u{0085}there", 32, "note").is_err());

    assert_eq!(sanitize_error_message("bad\n\tmsg\x7f"), "bad  msg");
    assert_eq!(sanitize_error_message("\x00\n   "), "handler_error");
    assert_eq!(sanitize_error_message_fallback("\t", "custom_fb"), "custom_fb");
    // Multi-byte UTF-8 truncation cleanly backs off to char boundary
    let long_utf8 = format!("{}é{}", "a".repeat(MAX_ERROR_BYTES - 1), "z".repeat(20));
    let sanitized = sanitize_error_message(&long_utf8);
    assert!(sanitized.len() <= MAX_ERROR_BYTES);
    assert!(sanitized.ends_with('a'));
    // String with only spaces before truncation boundary falls back
    let spaces_then_text = format!("{}x", " ".repeat(MAX_ERROR_BYTES + 10));
    assert_eq!(sanitize_error_message_fallback(&spaces_then_text, "fb"), "x");

    // Origins & build URLs (HTTPS, IPv6 loopback, default vs custom ports, rejections)
    assert_eq!(validate_origin("https://CI.Example.Test:443").unwrap(), "https://ci.example.test");
    assert_eq!(validate_origin("https://ci.example.test:8443").unwrap(), "https://ci.example.test:8443");
    assert_eq!(validate_origin("http://127.0.0.1:80").unwrap(), "http://127.0.0.1");
    assert_eq!(validate_origin("http://[::1]:8080").unwrap(), "http://[::1]:8080");
    assert_eq!(validate_origin("http://[::1]").unwrap(), "http://[::1]");
    assert!(validate_origin("https://ci.example.test/").is_err());
    assert!(validate_origin("https://ci.example.test/path").is_err());
    assert!(validate_origin("https://ci.example.test extra").is_err());
    assert!(validate_origin("ftp://ci.example.test").is_err());
    assert!(validate_origin("https://user@ci.example.test").is_err());
    assert!(validate_origin("http://ci.example.test").is_err());
    assert!(validate_origin("https://ci.example.test:0").is_err());
    assert!(validate_origin("https://ci.example.test:70000").is_err());
    assert!(validate_origin("https://[::1").is_err());
    assert!(validate_origin("https://[::1]extra").is_err());
    assert!(validate_origin("https://[::1]:notaport").is_err());
    assert!(validate_origin("https://").is_err());

    assert_eq!(
        validate_build_url(
            "https://ci.example.test/job/homelab/1/",
            Some("https://CI.Example.Test:443"),
        )
        .unwrap(),
        "https://ci.example.test/job/homelab/1/"
    );
    assert!(validate_build_url("https://ci.example.test/1", Some("https://other.test")).is_err());
    assert!(validate_build_url("HTTPS://ci.example.test/1", None).is_err());
    assert!(validate_build_url("https://ci.example.test/1 2", None).is_err());

    // Timestamps: offsets (+HH:MM, -HHMM), fractional padding/truncation, space sep, rejections, utc_now_iso
    assert_eq!(
        parse_utc_timestamp("2026-01-01T02:30:00+02:30").unwrap(),
        "2026-01-01T00:00:00Z"
    );
    assert_eq!(
        parse_utc_timestamp("2026-02-28 20:00:00.1234567-0400").unwrap(),
        "2026-03-01T00:00:00.123456Z"
    );
    assert!(parse_utc_timestamp("2026-06-15T12:00:00").is_err()); // missing offset
    assert!(parse_utc_timestamp("2026-06-15T+01:00").is_err()); // index == 0
    assert!(parse_utc_timestamp("2026-06-15T12:00:00+01").is_err()); // bad offset len
    assert!(parse_utc_timestamp("2026-06-15T12:00:00.Z").is_err()); // empty fraction
    assert!(parse_utc_timestamp("2026-06-15T12:00:00.abcZ").is_err()); // non-digit fraction
    assert!(parse_utc_timestamp("2026-13-01T12:00:00Z").is_err()); // bad month
    assert!(parse_utc_timestamp("2026-06-15T25:00:00Z").is_err()); // bad hour
    assert!(parse_utc_timestamp("2026-06-15T12:00:00:00Z").is_err()); // extra colon

    let now = utc_now_iso();
    assert!(now.ends_with('Z') && now.len() >= 20);
    assert!(parse_utc_timestamp(&now).is_ok());

    // pipeline_policy compile args & serialization
    assert_eq!(
        AffectedMainBuild::Compile.repository_tool_args(),
        ["affected", "build", "--main"]
    );
    let main_plan = plan_pipeline(PipelineScope::Main);
    let encoded = serde_json::to_value(main_plan).expect("serialize plan");
    assert_eq!(encoded["scope"], json!("main"));
}
