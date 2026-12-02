use super::*;

fn sha(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn digest(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

#[test]
fn verdict_current_when_base_and_digest_match() {
    let ctx = PinContext::new(sha('a'), sha('a'), digest('1'), digest('1'), 0).unwrap();
    let report = evaluate_pin_context(&ctx).unwrap();
    assert_eq!(report.verdict, PinVerdict::Current);
    assert_eq!(report.verdict.as_str(), "current");
    assert!(report.base_revision.is_none());
    assert!(report.policy_digest.is_none());
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["verdict"], "current");
    assert!(json.get("base_revision").is_none());
    assert!(json.get("policy_digest").is_none());
}

#[test]
fn verdict_stale_base_reports_old_and_new_revisions() {
    let ctx = PinContext::new(sha('a'), sha('b'), digest('1'), digest('1'), 1).unwrap();
    let report = evaluate_pin_context(&ctx).unwrap();
    assert_eq!(report.verdict, PinVerdict::StaleBase);
    assert_eq!(report.verdict.as_str(), "stale-base");
    assert_eq!(
        report.base_revision,
        Some(PinDrift {
            old: sha('a'),
            new: sha('b'),
        })
    );
    assert!(report.policy_digest.is_none());
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["verdict"], "stale-base");
    assert_eq!(json["base_revision"]["old"], sha('a'));
    assert_eq!(json["base_revision"]["new"], sha('b'));
    assert_eq!(json["context"]["generation_count"], 1);
}

#[test]
fn verdict_stale_digest_reports_old_and_new_digests() {
    let ctx = PinContext::new(sha('a'), sha('a'), digest('2'), digest('1'), 0).unwrap();
    let report = evaluate_pin_context(&ctx).unwrap();
    assert_eq!(report.verdict, PinVerdict::StaleDigest);
    assert_eq!(report.verdict.as_str(), "stale-digest");
    assert!(report.base_revision.is_none());
    assert_eq!(
        report.policy_digest,
        Some(PinDrift {
            old: digest('1'),
            new: digest('2'),
        })
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["verdict"], "stale-digest");
    assert_eq!(json["policy_digest"]["old"], digest('1'));
    assert_eq!(json["policy_digest"]["new"], digest('2'));
}

#[test]
fn verdict_both_reports_both_drifts() {
    let ctx = PinContext::new(sha('a'), sha('c'), digest('2'), digest('1'), 2).unwrap();
    let report = evaluate_pin_context(&ctx).unwrap();
    assert_eq!(report.verdict, PinVerdict::Both);
    assert_eq!(report.verdict.as_str(), "both");
    assert_eq!(
        report.base_revision,
        Some(PinDrift {
            old: sha('a'),
            new: sha('c'),
        })
    );
    assert_eq!(
        report.policy_digest,
        Some(PinDrift {
            old: digest('1'),
            new: digest('2'),
        })
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["verdict"], "both");
}

#[test]
fn invalid_pin_context_is_rejected_purely() {
    assert!(matches!(
        PinContext::new("not-a-sha", sha('a'), digest('1'), digest('1'), 0),
        Err(RepoToolError::Config(_))
    ));
    assert!(matches!(
        PinContext::new(
            sha('a').to_uppercase(),
            sha('a'),
            digest('1'),
            digest('1'),
            0
        ),
        Err(RepoToolError::Config(_))
    ));
    assert!(matches!(
        PinContext::new(sha('a'), sha('a'), "short", digest('1'), 0),
        Err(RepoToolError::Config(_))
    ));
    assert!(matches!(
        PinCheckInput::with_main_ref(sha('a'), "--bad-ref", digest('1'), digest('1'), 0),
        Err(RepoToolError::Config(_))
    ));
    assert!(matches!(
        PinCheckInput::with_main_ref(sha('a'), "a..b", digest('1'), digest('1'), 0),
        Err(RepoToolError::Config(_))
    ));
}
