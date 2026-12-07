use super::*;

pub(super) fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w: &mut World, _| {
                w.db = Some(shared_db());
                Ok(())
            },
        )
        .given(
            "the reviewer can approve an implementation that awaits publication",
            |w: &mut World, _| {
                w.seed_approved_implementation();
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail the first build and pass the second",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::Merged,
                ]);
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail the build",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([ScriptedMergeOutcome::VerificationFailure]);
                Ok(())
            },
        )
        .given(
            "the repair worker can produce no source changes",
            |w: &mut World, _| {
                w.no_source_changes_prepared = true;
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail every build",
            |w: &mut World, _| {
                w.configured_budget = 2;
                w.delivery_store = Some(SagaDeliveryStore::new(w.db(), w.configured_budget));
                w.merge_outcomes = VecDeque::from([
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::VerificationFailure,
                ]);
                Ok(())
            },
        )
        .given(
            "the merge provider can report a mutable merge conflict",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([ScriptedMergeOutcome::MutableConflict]);
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the failed build and its repair",
            |w: &mut World, _| {
                // Attempt 1 fails verification during MergeWorker::process, queuing repair #1.
                w.run_next_merge(true)?;
                w.complete_queued_repair()?;
                // Coordinator advances phase for repair round; Attempt 2 succeeds and merges.
                w.run_next_merge(true)?;
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator final tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the repair attempt",
            |w: &mut World, _| {
                ensure(
                    w.no_source_changes_prepared,
                    "repair worker must be seeded before ticking repair attempt",
                )?;
                // Trigger initial delivery failure so repair child task #1 is queued.
                w.run_next_merge(true)?;
                let (repair_id, repair_review_id, attempt_id, base_rev, workspace_digest, corr_id) = {
                    let db_handle = w.db();
                    let mut db = db_handle.lock().unwrap_or_else(|p| p.into_inner());
                    let repair_id_str = db
                        .tasks
                        .iter()
                        .find(|(_, t)| t["status"].as_str() == Some("queued"))
                        .map(|(id, _)| id.clone())
                        .ok_or("expected queued repair task")?;
                    let repair_id = Uuid::parse_str(&repair_id_str).expect("uuid");
                    let attempt_id = Uuid::new_v4();
                    let review_id = Uuid::new_v4();
                    let base_rev = "b".repeat(40);
                    let workspace_digest = "9".repeat(64);
                    let corr_id = db.tasks[&repair_id_str]["correlation_id"].clone();
                    let published_at = db.now_iso();
                    if let Some(task) = db.tasks.get_mut(&repair_id_str) {
                        task["status"] = json!("awaiting_review");
                        task["attempt_phase"] = json!("stopped");
                        task["reservation_active"] = json!(false);
                        task["published_at"] = json!(published_at);
                        task["result_sha256"] = json!("3".repeat(64));
                        task["latest_attempt_id"] = json!(attempt_id.to_string());
                    }
                    let receipt_id = Uuid::new_v4().to_string();
                    db.receipts.insert(
                        receipt_id.clone(),
                        json!({
                            "receipt_id": receipt_id,
                            "task_id": repair_id_str,
                            "attempt_id": attempt_id.to_string(),
                        }),
                    );
                    db.reviews.insert(
                        review_id.to_string(),
                        json!({
                            "id": review_id.to_string(),
                            "review_id": review_id.to_string(),
                            "task_id": repair_id_str,
                            "attempt_id": attempt_id.to_string(),
                            "plan_decision_id": w.decision_id.to_string(),
                            "project_alias": "homelab",
                            "base_revision": base_rev,
                            "workspace_digest": workspace_digest,
                            "parent_result_sha256": "3".repeat(64),
                            "round": 1,
                            "stagnant_rounds": 0,
                            "infrastructure_retries": 0,
                            "policy": {
                                "version": "forge-repair-v1",
                                "max_rounds": 3,
                                "max_stagnant_rounds": 1,
                                "max_infrastructure_retries": 2,
                            },
                            "status": "pending",
                            "phase": "local",
                        }),
                    );
                    (
                        repair_id,
                        review_id,
                        attempt_id,
                        base_rev,
                        workspace_digest,
                        corr_id,
                    )
                };
                w.repair_task_ids.push(repair_id);
                let _ = (repair_review_id, attempt_id, corr_id);

                // Script exact MemoryProcessClient responses for real GitRepositoryProvider::prepare
                // culminating in empty stdout from `git diff --cached --name-only -z` (`publication_clients.rs:1324`).
                let mem = MemoryProcessClient::new();
                mem.push_exit(0, b"", b""); // git clone
                mem.push_exit(0, format!("{base_rev}\n").into_bytes(), b""); // rev-parse base (canonical)
                mem.push_exit(0, b"", b""); // git fetch
                mem.push_exit(0, format!("{base_rev}\n").into_bytes(), b""); // rev-parse base (repository)
                mem.push_exit(0, b"", b""); // git checkout --detach
                mem.push_exit(0, b"", b""); // git checkout -b
                mem.push_exit(0, b"", b""); // git add --all -- .
                mem.push_exit(0, b"", b""); // git diff --cached --name-only -z -> EMPTY => no_source_changes!

                let pub_cfg = w.pub_config.clone().expect("pub_cfg");
                let real_git = build_real_git_provider(&pub_cfg, mem.clone());
                let worker_git = build_real_git_provider(&pub_cfg, MemoryProcessClient::new());
                let cand_git = Box::new(build_real_git_provider(&pub_cfg, MemoryProcessClient::new()));

                let delivery_store = Arc::new(w.delivery_store.clone().expect("delivery store"));
                let snapshot_data = ReviewSnapshot {
                    files: vec![SnapshotFileData {
                        path: "README.md".to_string(),
                        kind: "file".to_string(),
                        data: b"unchanged\n".to_vec(),
                        executable: false,
                    }],
                    workspace_digest,
                };
                let review_cfg = ReviewConfig::new(
                    BTreeSet::from(["homelab".to_string()]),
                    Vec::new(),
                    json!([]),
                    pub_cfg.state_root(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                );
                let candidates = ReviewedCandidateProvider::new(
                    pub_cfg.state_root(),
                    json!([]),
                    json!([]),
                    "forge-sdlc-jenkins-v1".to_string(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                    cand_git,
                    None,
                );
                let reviewer = ReviewWorker::new(
                    review_cfg,
                    delivery_store.clone(),
                    Box::new(StaticSnapshotPort {
                        snapshot: snapshot_data.clone(),
                    }),
                    Box::new(real_git),
                    Box::new(NoopChecksPort),
                    candidates,
                    None,
                    None,
                    None,
                    None,
                    Arc::new(AtomicBool::new(false)),
                );

                let dummy_cand = ReviewedCandidateProvider::new(
                    pub_cfg.state_root(),
                    json!([]),
                    json!([]),
                    "forge-sdlc-jenkins-v1".to_string(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                    Box::new(build_real_git_provider(&pub_cfg, MemoryProcessClient::new())),
                    None,
                );
                let pull_requests = GitHubPullRequestClient::new(
                    pub_cfg.clone(),
                    Box::new(ProcessCommandExecutor::new(MemoryProcessClient::new())),
                );
                let mut pub_worker = PublicationWorker::new(
                    pub_cfg,
                    delivery_store,
                    Box::new(StaticSnapshotPort {
                        snapshot: snapshot_data,
                    }),
                    worker_git,
                    Box::new(NoopChecksPort),
                    pull_requests,
                    dummy_cand,
                );
                pub_worker.reviewer = Some(reviewer);

                let ran = pub_worker
                    .run_once()
                    .map_err(|e| format!("PublicationWorker::run_once failed: {e}"))?;
                ensure(ran, "PublicationWorker::run_once should process pending review")?;

                w.no_source_changes_proc = Some(mem);
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator escalate tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the repair budget",
            |w: &mut World, _| {
                // Round 1 fails -> repair #1 queued; Round 2 fails -> repair #2 queued;
                // Round 3 fails -> budget (2) exhausted -> Conflict -> merge_finish("handoff").
                for round_idx in 0..w.configured_budget {
                    w.run_next_merge(true)?;
                    w.complete_queued_repair()?;
                    let _ = round_idx;
                }
                w.run_next_merge(true)?;
                w.coordinator()
                    .run_once(3.0)
                    .map_err(|e| format!("coordinator budget tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the merge worker processes the approved publication",
            |w: &mut World, _| {
                w.run_next_merge(false)?;
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator conflict tick failed: {e}"))?;
                Ok(())
            },
        )
        .then(
            "the event stream shows a CI failure checkpoint and a queued repair",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let ci_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("checkpoint")
                        && e["payload"]["policy"].as_str() == Some("forge-native-delivery-repair-v1")
                        && e["payload"]["status"].as_str() == Some("repair")
                });
                let repair_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("queued")
                        && e["payload"]["repair_for_task_id"].as_str()
                            == Some(&w.impl_task_id.to_string())
                });
                let merge_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("checkpoint")
                        && e["payload"]["status"].as_str() == Some("merged")
                });
                let ordered = match (ci_idx, repair_idx, merge_idx) {
                    (Some(ci), Some(rep), Some(mrg)) => ci < rep && rep < mrg,
                    _ => false,
                };
                let corr_consistent = db
                    .events
                    .iter()
                    .all(|e| e["correlation_id"].as_str() == Some(&w.correlation_id))
                    && db
                        .tasks
                        .values()
                        .all(|t| t["correlation_id"].as_str() == Some(&w.correlation_id));
                ensure(
                    ordered && corr_consistent,
                    format!(
                        "expected ordered (CI failure -> queued repair -> merge completion) events and correlation continuity: indices=({ci_idx:?}, {repair_idx:?}, {merge_idx:?}), events={:?}",
                        db.events
                    ),
                )
            },
        )
        .then("the delivery is merged and verified", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let merged_action = db.actions.values().any(|a| {
                a["kind"].as_str() == Some("merge")
                    && a["status"].as_str() == Some("completed")
                    && a["finish_receipt"]["status"].as_str() == Some("merged")
            });
            let merged_event = db.events.iter().any(|e| {
                e["kind"].as_str() == Some("checkpoint")
                    && e["payload"]["status"].as_str() == Some("merged")
            });
            ensure(
                merged_action && merged_event,
                format!("expected merged action and checkpoint event: {:?}", db.actions),
            )
        })
        .then("the workflow is completed", |w: &mut World, _| {
            let wf = w.workflow_row();
            ensure(
                wf["phase"].as_str() == Some("completed"),
                format!("expected workflow phase completed, got {wf:?}"),
            )
        })
        .then(
            "the workflow escalates with cause no source changes",
            |w: &mut World, _| {
                let proc_double = w
                    .no_source_changes_proc
                    .as_ref()
                    .ok_or("no_source_changes process double missing")?;
                let hit_diff_cached = proc_double.recorded_requests().iter().any(|req| {
                    req.argv
                        .windows(4)
                        .any(|w| w == ["diff", "--cached", "--name-only", "-z"])
                });
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let review_handoff = db.reviews.values().any(|r| {
                    r["status"].as_str() == Some("handoff")
                        && r["reason"].as_str() == Some("no_source_changes")
                });
                let wf = &db.workflows[&w.workflow_id.to_string()];
                ensure(
                    hit_diff_cached
                        && review_handoff
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && wf["escalation_reason"].as_str() == Some("no_source_changes"),
                    format!("no_source_changes assertions failed: hit_diff={hit_diff_cached} review={review_handoff} wf={wf:?}"),
                )
            },
        )
        .then("no further repair is queued", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let open_or_second_repair = db.tasks.values().any(|t| {
                let id_str = t["id"].as_str().unwrap_or("");
                id_str != w.impl_task_id.to_string()
                    && id_str != w.root_task_id.to_string()
                    && !w.repair_task_ids.iter().any(|id| id.to_string() == id_str)
            });
            ensure(
                w.repair_task_ids.len() == 1 && !open_or_second_repair,
                format!("unexpected extra repair tasks: {:?}", db.tasks),
            )
        })
        .then(
            "the merge finishes as handoff and the workflow escalates with budget exhausted",
            |w: &mut World, _| {
                let merge_id = w.last_merge_id.ok_or("missing final merge_id")?.to_string();
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let final_merge = &db.actions[&merge_id];
                let wf = &db.workflows[&w.workflow_id.to_string()];
                ensure(
                    final_merge["status"].as_str() == Some("handoff")
                        && final_merge["finish_receipt"]["status"].as_str() == Some("handoff")
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && wf["escalation_cause"].as_str() == Some("budget_exhausted"),
                    format!("expected handoff + budget_exhausted escalation: merge={final_merge:?} wf={wf:?}"),
                )
            },
        )
        .then(
            "the number of repair attempts equals the configured budget",
            |w: &mut World, _| {
                let attempts = w
                    .delivery_store
                    .as_ref()
                    .ok_or("missing delivery store")?
                    .repair_attempts();
                ensure(
                    attempts == w.configured_budget && w.repair_task_ids.len() == w.configured_budget,
                    format!(
                        "expected {} repair attempts, got attempts={} tasks={}",
                        w.configured_budget,
                        attempts,
                        w.repair_task_ids.len()
                    ),
                )
            },
        )
        .then(
            "the merge finishes as needs reconcile and the workflow escalates without silent merge",
            |w: &mut World, _| {
                let merge_id = w.last_merge_id.ok_or("missing merge_id")?.to_string();
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let merge_row = &db.actions[&merge_id];
                let wf = &db.workflows[&w.workflow_id.to_string()];
                let any_merged = db
                    .events
                    .iter()
                    .any(|e| e["payload"]["status"].as_str() == Some("merged"));
                ensure(
                    merge_row["status"].as_str() == Some("needs_reconcile")
                        && merge_row["finish_receipt"]["status"].as_str() == Some("needs_reconcile")
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && !any_merged,
                    format!("expected needs_reconcile escalation without merge: merge={merge_row:?} wf={wf:?}"),
                )
            },
        )
        .then(
            "no automatic repair or retry is queued past the conflict",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let queued_repairs = db
                    .tasks
                    .values()
                    .filter(|t| t["status"].as_str() == Some("queued"))
                    .count();
                let merge_actions = db
                    .actions
                    .values()
                    .filter(|a| a["kind"].as_str() == Some("merge"))
                    .count();
                ensure(
                    queued_repairs == 0 && w.repair_task_ids.is_empty() && merge_actions == 1,
                    format!("expected zero repairs/retries after conflict, got queued={queued_repairs} merges={merge_actions}"),
                )
            },
        )
}
