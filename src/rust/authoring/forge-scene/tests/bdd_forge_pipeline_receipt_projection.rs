use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::publication::pipeline_projection::{project_correlation_cicd, CorrelationParams};
use serde_json::{json, Value};

const FEATURE: &str = include_str!("../features/forge_pipeline_receipt_projection.feature");
const ACTION: &str = "build-14";
const COMMIT: &str = "reviewed-candidate";

#[derive(Default)]
struct World {
    receipt_rows: Vec<Value>,
    lifecycle: Vec<Value>,
    hosted: Vec<Value>,
    post_merge: Vec<Value>,
    release: Option<String>,
    view: Value,
}

impl World {
    fn project(&mut self) {
        self.view = project_correlation_cicd(CorrelationParams {
            correlation_id: "fixture-correlation".into(),
            branch_state: Some(json!({"branch_name":"feature/codex"})),
            waiting_on_branch_owner: false,
            stage_results: std::mem::take(&mut self.receipt_rows),
            lifecycle_events: std::mem::take(&mut self.lifecycle),
            hosted_observations: std::mem::take(&mut self.hosted),
            post_merge_runs: std::mem::take(&mut self.post_merge),
            release_status: self.release.take(),
            now: Some(300.0),
        });
    }

    fn run(&self) -> Result<&Value, String> {
        let runs = self.view["runs"].as_array().ok_or("missing CI runs")?;
        let [run] = runs.as_slice() else {
            return Err(format!("expected one correlated run, got {}", runs.len()));
        };
        Ok(run)
    }

    fn stage(&self, id: &str) -> Result<&Value, String> {
        self.run()?["stages"]
            .as_array()
            .and_then(|stages| stages.iter().find(|stage| stage["stage_id"] == id))
            .ok_or_else(|| format!("missing {id} stage"))
    }
}

fn receipt_row(index: u64, stage: &str, phase: &str, status: &str) -> Value {
    json!({
        "action_id": ACTION, "commit_sha": COMMIT, "build_number": 14,
        "branch_name": "feature/codex", "branch_scope": "detached", "pipeline_scope": "branch",
        "stage_index": index, "logical_stage_id": stage, "phase_id": phase, "status": status
    })
}

fn recorded_test_phases(world: &mut World) {
    let mut passed = receipt_row(30, "unit-tests", "core-tests", "passed");
    passed["returncode"] = json!(0);
    passed["duration_ms"] = json!(21);
    passed["tests_passed"] = json!(11);
    passed["tests_skipped"] = json!(2);
    passed["log_byte_count"] = json!(100);
    passed["test_summary"] =
        json!({"framework":"rust","cases":[{"name":"core::valid_input","status":"passed"}]});

    let mut failed = receipt_row(31, "unit-tests", "component-tests", "failed");
    failed["returncode"] = json!(101);
    failed["duration_ms"] = json!(8);
    failed["tests_passed"] = json!(3);
    failed["tests_failed"] = json!(1);
    failed["log_byte_count"] = json!("25");
    failed["error_excerpt"] = json!("component::retry exhausted the fixture budget");
    failed["test_summary"] = json!({"cases":[{"name":"component::retry","status":"failed"}]});

    world.receipt_rows = vec![
        failed,
        passed,
        receipt_row(2, "imports-deps", "imports", "passed"),
        receipt_row(1, "preflight-format", "format", "passed"),
        receipt_row(3, "compile", "core-build", "passed"),
        json!({"stage_index":99,"status":"passed"}),
    ];
    world.lifecycle = vec![
        json!({"sequence":2,"action_id":ACTION,"event_kind":"build_completed","occurred_at":250}),
        json!({"sequence":1,"action_id":ACTION,"event_kind":"build_started","occurred_at":200}),
        json!({"sequence":3,"job_name":"forge-native-candidate","build_number":14,"commit_sha":COMMIT,"event_kind":"build_started","occurred_at":205}),
    ];
    world.hosted = vec![json!({
        "candidate_commit":COMMIT, "checks":[{"name":"check","action_id":ACTION,"status":"success"}]
    })];
}

#[test]
fn pipeline_receipt_projection_contract() {
    let steps = Steps::<World>::new()
        .given("Forge can read a branch receipt alongside related lifecycle and hosted observations", |world, _| {
            recorded_test_phases(world);
            Ok(())
        })
        .given("Forge can read a receipt with more test cases and subphases than fit in the CI view", |world, _| {
            world.receipt_rows = (0..70).rev().map(|index| {
                let name = format!("test-{index}");
                let mut phase = receipt_row(index, "unit-tests", &name, "passed");
                phase["tests_passed"] = json!(1);
                phase["test_summary"] = json!({"cases":[{"name":name,"status":"passed"}]});
                phase
            }).collect();
            Ok(())
        })
        .given("Forge can read a successful main verification and a deploying portal release", |world, _| {
            world.post_merge.push(json!({
                "post_merge_id":"main-verification-28", "status":"passed", "merge_commit":"main-candidate",
                "created_at":220, "updated_at":235, "receipt":{"build_number":28}
            }));
            world.release = Some("deploying".into());
            Ok(())
        })
        .given("Forge can read ten completed verification records in reverse order", |world, _| {
            world.post_merge = (0..10).rev().map(|index| json!({
                "post_merge_id":format!("verification-{index}"),"status":"failed",
                "created_at": 200 + index, "updated_at": 220 + index,
                "summary":"QA smoke failed"
            })).collect();
            Ok(())
        })
        .when("the operator opens the CI view for the correlation", |world, _| {
            world.project();
            Ok(())
        })
        .then("the view contains one branch run with the receipt outcome and lifecycle timestamps", |world, _| {
            let run = world.run()?;
            ensure(world.view["correlation_id"] == "fixture-correlation"
                && world.view["branch_state"]["branch_name"] == "feature/codex"
                && run["action_id"] == ACTION && run["build_number"] == 14
                && run["pipeline_scope"] == "branch" && run["status"] == "failed"
                && run["phase"] == "complete" && run["availability"] == "available"
                && run["started_at"] == 200 && run["completed_at"] == 250,
                "expected one authoritative branch run with the recorded identifiers and timestamps")
        })
        .then("the test stage combines its phases and preserves the recorded failure", |world, _| {
            let stage = world.stage("unit-tests")?;
            ensure(stage["status"] == "failed" && stage["returncode"] == 101 && stage["error_count"] == 1
                && stage["error_excerpt"] == "component::retry exhausted the fixture budget",
                "expected the actual phase failure and return code")?;
            ensure(stage["duration_ms"] == 29 && stage["tests_passed"] == 14
                && stage["tests_failed"] == 1 && stage["tests_skipped"] == 2
                && stage["has_console_log"] == true && stage["log_byte_count"] == 125,
                "expected aggregate phase metrics and log bytes")?;
            ensure(stage["sub_phases"][0]["phase_id"] == "core-tests"
                && stage["sub_phases"][1]["phase_id"] == "component-tests"
                && stage["test_framework"] == "rust"
                && stage["test_cases"] == json!([
                    {"name":"core::valid_input","status":"passed"},
                    {"name":"component::retry","status":"failed"}
                ]), "expected recorded cases and subphases ordered by stage index")
        })
        .then("the stages after the failure show as unrun", |world, _| {
            let stages: Vec<_> = world.run()?["stages"].as_array().ok_or("missing stages")?
                .iter().map(|stage| stage["stage_id"].as_str().unwrap_or_default()).collect();
            ensure(stages == ["preflight-format","imports-deps","compile","unit-tests","lint-contracts","in-memory-backend"],
                "expected stages in the branch catalog order")?;
            for stage_id in ["lint-contracts", "in-memory-backend"] {
                let stage = world.stage(stage_id)?;
                ensure(stage["status"] == "not_run" && stage["returncode"].is_null(),
                    format!("expected no execution for {stage_id}"))?;
            }
            Ok(())
        })
        .then("the view preserves aggregate counts and shows the first 64 cases and subphases", |world, _| {
            let stage = world.stage("unit-tests")?;
            let phases = stage["sub_phases"].as_array().ok_or("missing subphases")?;
            let cases = stage["test_cases"].as_array().ok_or("missing cases")?;
            ensure(stage["tests_passed"] == 70 && phases.len() == 64 && cases.len() == 64,
                "expected full aggregates and a cap on display detail")?;
            ensure(cases.iter().zip(phases).enumerate().all(|(index, (case, phase))| {
                let name = format!("test-{index}");
                case["name"] == name && phase["phase_id"] == name
            }), "expected the bounded details in phase order")
        })
        .then("the verification stages show as passed and the portal release runs without a completed exit code", |world, _| {
            let run = world.run()?;
            ensure(run["branch_name"] == "main" && run["build_number"] == 28
                && run["status"] == "passed" && run["phase"] == "complete"
                && run["started_at"] == 220 && run["completed_at"] == 235,
                "expected the completed main verification record")?;
            for id in ["ci-verified", "real-browser", "backend-suites"] {
                ensure(world.stage(id)?["status"] == "passed", format!("expected {id} to pass"))?;
            }
            let release = world.stage("portal-release")?;
            ensure(release["status"] == "running" && release["returncode"].is_null(),
                "expected independent release progress without a completed exit code")
        })
        .then("the view shows the newest eight runs in chronological order", |world, _| {
            let runs = world.view["runs"].as_array().ok_or("missing runs")?;
            ensure(runs.len() == 8, "expected eight recent runs")?;
            for (index, run) in (2..10).zip(runs) {
                ensure(run["run_id"] == format!("verification-{index}")
                    && run["started_at"] == 200 + index
                    && run["completed_at"] == 220 + index
                    && run["status"] == "failed"
                    && run["stages"][0]["error_excerpt"] == "QA smoke failed",
                    format!("unexpected historical run at {index}"))?;
            }
            Ok(())
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 4);
}
