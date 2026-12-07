//! Exercise Forge's read-only Git conflict scan through the process port.

use forge_repo_tools::boot::memory::MemoryRepoProcess;
use forge_repo_tools::conflict_scan::{
    run_conflict_scan, ConflictContext, ConflictScanInput, ScanVerdict,
};
use forge_repo_tools::error::RepoToolError;
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::Path;

const FEATURE: &str = include_str!("../features/forge_workspace_merge_preview.feature");
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FEATURE_TIP: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGE_BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REPO: &str = "/fixture/workspace";
const CONFLICTED_PATH: &str = "src/worker.rs";

#[derive(Default)]
struct World {
    process: MemoryRepoProcess,
    report: Option<Result<ConflictContext, RepoToolError>>,
}

impl World {
    fn observe_merge_base(&self) {
        self.process.push_response(0, MERGE_BASE.as_bytes(), b"");
    }

    fn assert_requests(&self, conflict: bool) -> Result<(), String> {
        let mut expected = vec![
            vec!["merge-base", MAIN, FEATURE_TIP],
            vec![
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                MAIN,
                FEATURE_TIP,
            ],
        ];
        let range = format!("{MERGE_BASE}..{MAIN}");
        if conflict {
            expected.push(vec![
                "log",
                "-n",
                "1",
                "--format=%H%x1f%an%x1f%ae%x1f%s",
                &range,
                "--",
                CONFLICTED_PATH,
            ]);
        }
        let requests = self.process.recorded_requests();
        ensure(
            requests
                .iter()
                .map(|request| &request.args)
                .eq(expected.iter())
                && requests.iter().all(|request| {
                    request.program == "git" && request.cwd.as_deref() == Some(Path::new(REPO))
                }),
            format!("unexpected Git requests: {requests:?}"),
        )
    }
}

#[test]
fn workspace_merge_preview_distinguishes_conflict_from_failure() {
    let steps = Steps::<World>::new()
        .given("the repository scanner can inspect a feature tip and a main tip that conflict", |world, _| {
            world.observe_merge_base();
            world.process.push_response(
                1,
                format!("{MAIN}\n{CONFLICTED_PATH}\n{CONFLICTED_PATH}\n").as_bytes(),
                b"",
            );
            world.process.push_response(0, b"", b"");
            Ok(())
        })
        .given("the repository scanner can encounter a Git execution failure after finding a merge base", |world, _| {
            world.observe_merge_base();
            world.process.push_response(128, b"", b"fatal: object unavailable");
            Ok(())
        })
        .given("the repository scanner can inspect tips with compatible changes", |world, _| {
            world.observe_merge_base();
            world.process.push_response(0, MAIN.as_bytes(), b"");
            Ok(())
        })
        .when("Forge scans their proposed merge", |world, _| {
            let input = ConflictScanInput::new(MAIN, FEATURE_TIP).map_err(|error| error.to_string())?;
            world.report = Some(run_conflict_scan(&world.process, Path::new(REPO), &input));
            Ok(())
        })
        .then("the report preserves both revisions and the unique conflicted paths", |world, _| {
            world.assert_requests(true)?;
            ensure(
                matches!(&world.report, Some(Ok(report))
                    if report.base == MAIN && report.candidate == FEATURE_TIP
                    && report.merge_base == MERGE_BASE && report.verdict != ScanVerdict::Clean
                    && report.conflicts.len() == 1 && report.conflicts[0].path == CONFLICTED_PATH),
                format!("expected scoped conflict evidence, got {:?}", world.report),
            )
        })
        .then("the scanner returns the execution error without a conflict report", |world, _| {
            world.assert_requests(false)?;
            ensure(
                matches!(&world.report, Some(Err(RepoToolError::Process(error)))
                    if error.contains("exit code 128") && error.contains("object unavailable")),
                format!("expected Git failure, got {:?}", world.report),
            )
        })
        .then("both revisions are retained in a clean report with no conflict entries", |world, _| {
            world.assert_requests(false)?;
            ensure(
                matches!(&world.report, Some(Ok(report))
                    if report.base == MAIN && report.candidate == FEATURE_TIP
                    && report.verdict == ScanVerdict::Clean && report.conflicts.is_empty()),
                format!("expected clean preview, got {:?}", world.report),
            )
        });

    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 3);
}
