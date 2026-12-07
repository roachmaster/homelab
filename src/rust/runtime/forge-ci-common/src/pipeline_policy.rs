//! Opt-in policy for planning the next native CI pipeline.
//!
//! This module describes required effects. It has no runtime authority: a
//! trusted verifier must bind each gate and a versioned receipt contract before
//! it can admit this plan. The receipt-bearing native v4 policy is independent.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineScope {
    Branch,
    Main,
}

/// An exclusive threshold for line totals from the workspace report.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct LineCoverageThreshold {
    exclusive_percent: u8,
}

impl LineCoverageThreshold {
    pub const fn exclusive_percent(self) -> u8 {
        self.exclusive_percent
    }

    /// Counts must be non-empty and a subset of the measured source lines.
    /// Use integer arithmetic to avoid rounding an insufficient result up.
    pub const fn accepts(self, covered: u64, measured: u64) -> bool {
        measured != 0
            && covered <= measured
            && (covered as u128) * 100 > (measured as u128) * self.exclusive_percent as u128
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AffectedMainBuild {
    Plan,
    Compile,
}

impl AffectedMainBuild {
    /// Arguments to the existing Forge repository tool. The verifier owns
    /// executable selection and the trusted pre-merge baseline.
    pub const fn repository_tool_args(self) -> &'static [&'static str] {
        match self {
            Self::Plan => &["affected", "build", "--main", "--dry-run"],
            Self::Compile => &["affected", "build", "--main"],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "parameters", rename_all = "snake_case")]
pub enum PipelineGate {
    Formatting,
    ImportsAndReexports,
    BranchCompilation,
    UnitTests,
    ComponentTests,
    InMemoryIntegrationTests,
    BranchLineCoverage(LineCoverageThreshold),
    AffectedMainBuild(AffectedMainBuild),
    PlaywrightJourneys,
    QaHarness,
    #[serde(rename = "postgresql_integration")]
    PostgreSqlIntegration,
    CandidateK3sSmoke,
}

// Keep the declaration's vocabulary closed when it is rendered into the typed plan.
const fn gate(name: &str) -> PipelineGate {
    match name.as_bytes() {
        b"formatting" => PipelineGate::Formatting,
        b"imports-and-reexports" => PipelineGate::ImportsAndReexports,
        b"branch-compilation" => PipelineGate::BranchCompilation,
        b"unit-tests" => PipelineGate::UnitTests,
        b"component-tests" => PipelineGate::ComponentTests,
        b"in-memory-integration" => PipelineGate::InMemoryIntegrationTests,
        b"branch-line-coverage" => PipelineGate::BranchLineCoverage(branch_line_threshold()),
        b"affected-main-plan" => PipelineGate::AffectedMainBuild(AffectedMainBuild::Plan),
        b"affected-main-compile" => PipelineGate::AffectedMainBuild(AffectedMainBuild::Compile),
        b"playwright-journeys" => PipelineGate::PlaywrightJourneys,
        b"qa-harness" => PipelineGate::QaHarness,
        b"postgresql-integration" => PipelineGate::PostgreSqlIntegration,
        b"candidate-k3s-smoke" => PipelineGate::CandidateK3sSmoke,
        _ => panic!("unknown gate in the native pipeline declaration"),
    }
}

forge_macros::render_template!(
    "runtime/forge-ci-common/resources/pipeline_policy.yaml",
    "runtime/forge-ci-common/templates/pipeline_policy.tmpl",
    "runtime/forge-ci-common/resources/pipeline_policy.schema.yaml",
);

/// The exact exclusive line threshold from the branch policy declaration.
pub const fn branch_line_threshold() -> LineCoverageThreshold {
    LineCoverageThreshold {
        exclusive_percent: LINE_COVERAGE_EXCLUSIVE_PERCENT,
    }
}

/// An ordered policy, intentionally independent of verifier admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct PipelinePlan {
    pub scope: PipelineScope,
    pub gates: &'static [PipelineGate],
}

pub const fn plan_pipeline(scope: PipelineScope) -> PipelinePlan {
    let gates = match scope {
        PipelineScope::Branch => BRANCH_GATES,
        PipelineScope::Main => MAIN_GATES,
    };
    PipelinePlan { scope, gates }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_policy_requires_strict_coverage_and_excludes_service_gates() {
        let plan = plan_pipeline(PipelineScope::Branch);
        let Some(PipelineGate::BranchLineCoverage(threshold)) = plan.gates.last() else {
            panic!("branch plan must end with line coverage");
        };
        assert_eq!(threshold.exclusive_percent(), 85);
        for (covered, total, passes) in [
            (0, 0, false),
            (101, 100, false),
            (8499, 10000, false),
            (8500, 10000, false),
            (8501, 10000, true),
            (u64::MAX, u64::MAX, true),
        ] {
            assert_eq!(threshold.accepts(covered, total), passes);
        }
        assert!(!plan.gates.iter().any(|gate| matches!(
            gate,
            PipelineGate::PlaywrightJourneys
                | PipelineGate::PostgreSqlIntegration
                | PipelineGate::CandidateK3sSmoke
        )));
    }

    #[test]
    fn main_policy_orders_affected_build_and_service_verification() {
        let plan = plan_pipeline(PipelineScope::Main);
        let position = |gate| plan.gates.iter().position(|value| *value == gate).unwrap();
        let prepare = PipelineGate::AffectedMainBuild(AffectedMainBuild::Plan);
        let compile = PipelineGate::AffectedMainBuild(AffectedMainBuild::Compile);
        assert!(position(prepare) < position(compile));
        for gate in [
            PipelineGate::PlaywrightJourneys,
            PipelineGate::QaHarness,
            PipelineGate::PostgreSqlIntegration,
            PipelineGate::CandidateK3sSmoke,
        ] {
            assert!(position(compile) < position(gate));
        }
        assert_eq!(
            AffectedMainBuild::Plan.repository_tool_args(),
            ["affected", "build", "--main", "--dry-run"]
        );
    }

    #[test]
    fn the_sealed_v4_contract_is_not_the_next_plan() {
        assert_ne!(PIPELINE_PROFILE, crate::native_policy::NATIVE_PROFILE);
        assert_eq!(
            crate::native_policy::native_gate_contract("main").unwrap(),
            "forge-sdlc-jenkins-v4:main"
        );
    }
}
