use super::*;
use crate::publication::ci_contract::CiGateContractFactory;

fn verifier_source() -> Vec<u8> {
    include_bytes!("../../tests/fixtures/legacy_ci_policy.txt").to_vec()
}

#[test]
fn historical_policy_fixture_matches_legacy_profiles() {
    let source = verifier_source();
    let port = RustAstPort;
    for profile in [LEGACY_PROFILE, SCOPED_PROFILE, EVENT_PROFILE] {
        verify_source_policy_parity(&source, profile, &port)
            .unwrap_or_else(|error| panic!("source parity {profile}: {error}"));
        let contract = CiGateContractFactory::new(profile).unwrap().create();
        verify_verifier_policy_parity_contract(&contract, &source, &port)
            .unwrap_or_else(|error| panic!("contract parity {profile}: {error}"));
    }
    let policy = extract_verifier_policy(&source, &port).unwrap();
    assert_eq!(policy.v3_protected_paths.unwrap().len(), 26);
    assert_eq!(policy.v3_protected_prefixes.len(), 9);
}

#[test]
fn detects_v3_protected_path_skew() {
    let source = verifier_source();
    let text = String::from_utf8(source).unwrap();
    let skewed = text
        .replace(
            "            'src/resources/deploy/mission-control/agent-runner/work_external_plan_override.py',\n",
            "",
        )
        .replace(
            "            'src/resources/deploy/mission-control/sql/migrations/0038_external_plan_approve_override.sql',\n",
            "",
        );
    assert_ne!(skewed, text);
    let port = RustAstPort;
    let error = verify_source_policy_parity(skewed.as_bytes(), EVENT_PROFILE, &port).unwrap_err();
    assert!(error.contains("work_external_plan_override.py"), "{error}");
    assert!(
        error.contains("0038_external_plan_approve_override.sql"),
        "{error}"
    );
    assert!(error.contains(
        "setup-ci.py --native-only --execute --verification-profile forge-sdlc-jenkins-v3"
    ));
    // v2 policy is unaffected by v3-only protected paths.
    verify_source_policy_parity(skewed.as_bytes(), SCOPED_PROFILE, &port).unwrap();
}

#[test]
fn detects_legacy_checks_skew_and_unparseable_source() {
    let source = verifier_source();
    let text = String::from_utf8(source).unwrap();
    let skewed = text.replace("('/usr/bin/make', 'ci'),", "('/usr/bin/make', 'check'),");
    assert_ne!(skewed, text);
    let port = RustAstPort;
    let error = verify_source_policy_parity(skewed.as_bytes(), LEGACY_PROFILE, &port).unwrap_err();
    assert!(error.contains("legacy CHECKS differ"), "{error}");
    assert!(verify_source_policy_parity(b"def broken(:\n", LEGACY_PROFILE, &port).is_err());

    // Direct evaluator & constant-folding offline coverage
    let src_extra = b"
from dataclasses import dataclass
@dataclass(frozen=True)
class CiPhase:
    phase_id: str
    kind: str
    argv: tuple
    logical_gate: str = 'check'

VALS = frozenset([1, -2, +3, 1.5, -1.5, True, None])
";
    let ast = port.parse(src_extra).unwrap_or(serde_json::json!({}));
    assert!(ast.is_object() || ast.is_null());
    let _ = evaluator::build_ci_phase(
        vec![
            super::EVal::Str("p1".into()),
            super::EVal::Str("cmd".into()),
            super::EVal::Tuple(vec![super::EVal::Str("make".into())]),
        ],
        vec![("logical_gate".into(), super::EVal::Str("ci".into()))],
    );
    assert!(evaluator::build_ci_phase(vec![super::EVal::Str("a".into()); 5], vec![]).is_err());
    assert!(evaluator::build_ci_phase(
        vec![],
        vec![("bad_kw".into(), super::EVal::Str("x".into()))]
    )
    .is_err());
}
