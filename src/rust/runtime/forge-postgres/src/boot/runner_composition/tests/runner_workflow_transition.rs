//! Actual protected worker/independent review/decision composition over an owned
//! disposable database. Fixture stop proofs do not claim a real OS/model turn.
use super::*;
use crate::boot::pg_work_store;
use crate::{
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    reconciler::ReconcilerApi,
    worker::{Claim, ResultManifest, StopProof, WorkerApi},
};
use forge_work::work_api::{decode, WorkCommand, WorkDestination};
use forge_work::workflow_tx::{WorkflowTx, WorkflowTxFactory};
use forge_work::{
    decision_requests::PlanDecideRequest, work_requests::PlanDecision, WorkAdmissionPort,
    WorkDecisionPort,
};

fn stopped(claim: &Claim) -> StopProof {
    StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    }
}
fn publish(
    worker: &mut WorkerApi,
    reconciler: &mut ReconcilerApi,
    claim: &Claim,
    text: &str,
) -> String {
    let sha = forge_work::canonical::sha256_hex(text.as_bytes());
    worker.append_result(claim, 0, text).unwrap();
    worker
        .publish(
            claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: sha.clone(),
                byte_count: text.len() as i64,
                chunk_count: 1,
            }),
            None,
            "Owned fixture result",
            &stopped(claim),
            None,
        )
        .unwrap()
        .unwrap();
    let lease = reconciler
        .pending_reconciliations(64)
        .unwrap()
        .into_iter()
        .find(|lease| lease.attempt_id == claim.attempt_id)
        .unwrap();
    let receipt = reconciler
        .reconcile(&lease, &"d".repeat(64), &stopped(claim))
        .unwrap();
    assert!(Uuid::parse_str(&receipt).is_ok());
    sha
}
#[test]
fn managed_plan_independent_review_and_implementation_share_one_transaction() {
    managed_author_chain(None);
}
#[test]
fn additional_agy_assignment_keeps_frozen_roles_through_independent_reviews() {
    managed_author_chain(Some("agy-primary"));
}
#[test]
fn default_grok_assignment_keeps_frozen_roles_with_agy_option_configured() {
    managed_author_chain(Some("grok-primary"));
}
fn managed_author_chain(option: Option<&str>) {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut cluster = DisposablePostgresCluster::start().unwrap();
    let author = option.unwrap_or("codex-author");
    let backend = if author == "agy-primary" {
        "antigravity"
    } else if author == "grok-primary" {
        "grok"
    } else {
        "codex"
    };
    let model = if author == "codex-author" {
        "gpt-5"
    } else {
        "fixture"
    };
    let mut config = if option.is_some() {
        super::runner_author_options_pg_tests::config()
    } else {
        super::runner_repair_pg_tests::config()
    };
    config.delivery_enabled = false;
    config.delivery_repair_projects.clear();
    config.delivery_repair_authors.clear();
    if option.is_none() {
        config.project_workflows[0].1.author_profile = author.into();
    }
    let mut pg = PgConfig::new(&config.owner);
    pg.host = cluster.root.to_string_lossy().into_owned();
    pg.user = "forge_agent".into();
    let normal = create_work_service(&config, &pg).unwrap();
    let snapshot = config
        .project_workflow("homelab")
        .unwrap()
        .for_author(author)
        .unwrap()
        .snapshot(
            &config,
            &config.repair_policy,
            &forge_work::work_config::native_policy_matches,
        )
        .unwrap();
    let command=decode(WorkDestination::Submit,"fixture",&json!({"kind":"work_submit","request_id":"fixture","project_alias":"homelab","base_revision":"a".repeat(40),"mode":"plan","agent_profile":author,"prompt":"Bound implementation plan","acceptance_criteria":"Independent review required","idempotency_key":"fused-plan","workflow_policy_digest":snapshot["policy_digest"]})).unwrap();
    let (_, reply) = normal
        .service
        .dispatch(WorkDestination::Submit, "fixture", command, None)
        .unwrap();
    let task = Uuid::parse_str(reply["event"]["task_id"].as_str().unwrap()).unwrap();
    for (alias, modes) in [
        (author, vec!["plan", "implement"]),
        ("codex-primary", vec!["review"]),
    ] {
        runtime
            .block_on(cluster.grant_worker(
                &config.owner,
                "homelab",
                alias,
                &modes,
                "forge_coding_worker",
            ))
            .unwrap();
    }
    let mut worker_pg = pg.clone();
    worker_pg.user = "forge_coding_worker".into();
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg.clone()).unwrap());
    let incarnation = Uuid::new_v4();
    worker
        .advertise(
            "fused-fixture",
            incarnation,
            &[crate::worker::AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some("a".repeat(40)),
            }],
            &[crate::worker::AdvertisedProfile {
                alias: author.into(),
                backend: backend.into(),
                model: model.into(),
                modes: vec!["plan".into(), "implement".into()],
            }],
            config
                .resolve_recipe(author, "plan")
                .unwrap()
                .policy_digest
                .as_deref()
                .unwrap(),
        )
        .unwrap();
    let mut critic_worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let critic_incarnation = Uuid::new_v4();
    critic_worker
        .advertise(
            "fused-critic",
            critic_incarnation,
            &[crate::worker::AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some("a".repeat(40)),
            }],
            &[crate::worker::AdvertisedProfile {
                alias: "codex-primary".into(),
                backend: "codex".into(),
                model: "gpt-5".into(),
                modes: vec!["review".into()],
            }],
            config
                .resolve_recipe("codex-primary", "review")
                .unwrap()
                .policy_digest
                .as_deref()
                .unwrap(),
        )
        .unwrap();
    let mut reconciler_pg = pg.clone();
    reconciler_pg.user = "forge_coding_reconciler".into();
    let mut reconciler = ReconcilerApi::new(PgSession::connect(reconciler_pg).unwrap());
    let plan = worker
        .claim("fused-fixture", incarnation, &[author.into()])
        .unwrap()
        .unwrap();
    assert_eq!(plan.task_id, task.to_string());
    let sha = publish(
        &mut worker,
        &mut reconciler,
        &plan,
        "Implement the bounded requested behavior with independent checks.",
    );
    let read = normal
        .service
        .dispatch(
            WorkDestination::Get,
            "fixture",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: task,
            },
            Some(1),
        )
        .unwrap()
        .1;
    let revision = read["event"]["task"]["revision"].as_i64().unwrap();
    let request = PlanDecideRequest {
        project_alias: "homelab".into(),
        task_id: task,
        expected_revision: revision,
        plan_attempt_id: plan.attempt_id,
        plan_sha256: sha,
        decision: PlanDecision::Resume,
        agent_profile: author.into(),
        idempotency_key: "public-bypass".into(),
        note: "Forged coordinator actor is insufficient".into(),
        recipe_digest: config.resolve_recipe(author, "implement").unwrap().digest,
        auto_repair: true,
        actor: crate::work_common::coordinator_actor(),
        cause: None,
    };
    let store = pg_work_store(&config, &pg).unwrap();
    assert!(
        matches!(store.plan_decide(&request),Err(WorkError::Rejected{status:409,ref code}) if code=="not_reviewable")
    );
    let public_resume = forge_work::work_requests::ResumeRequest {
        project_alias: "homelab".into(),
        task_id: task,
        expected_revision: revision,
        idempotency_key: "public-resume-bypass".into(),
        agent_profile: author.into(),
        reconciliation_receipt_id: Uuid::new_v4(),
        note: String::new(),
        allowed_modes: vec!["plan".into()],
        recipe_digest: request.recipe_digest.clone(),
        actor: crate::work_common::coordinator_actor(),
    };
    assert!(
        matches!(store.resume(&public_resume),Err(WorkError::Rejected{status:409,ref code}) if code=="not_reviewable")
    );
    let public_review = forge_work::decision_requests::ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: task,
        expected_revision: revision,
        review_id: Uuid::new_v4(),
        decision: forge_work::decision_requests::ReviewDecision::Approve,
        agent_profile: None,
        note: String::new(),
        idempotency_key: "public-review-bypass".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: None,
        actor: crate::work_common::coordinator_actor(),
    };
    assert!(
        matches!(store.review_decide(&public_review),Err(WorkError::Rejected{status:409,ref code}) if code=="not_reviewable")
    );
    let flow = build_workflow_store(
        &config,
        &crate::boot::DatabaseSessionFactory::new(pg.clone()),
    )
    .unwrap();
    let review_job = flow
        .claim("fused-coordinator")
        .expect("normal recovery/claim")
        .unwrap();
    assert_eq!(review_job["kind"], "review");
    flow.process(&review_job)
        .expect("normal independent reviewer admission");
    let critic = critic_worker
        .claim(
            "fused-critic",
            critic_incarnation,
            &["codex-primary".into()],
        )
        .unwrap()
        .unwrap();
    assert_eq!(critic.mode, "review");
    let target = critic_worker.read_review_target(&critic).unwrap().unwrap();
    let source: Value = serde_json::from_str(target["target_json"].as_str().unwrap()).unwrap();
    let verdict = review_verdict(&target, &source);
    publish(
        &mut critic_worker,
        &mut reconciler,
        &critic,
        &serde_json::to_string(&verdict).unwrap(),
    );
    let decide = flow
        .claim("fused-coordinator")
        .expect("normal recovery/claim")
        .unwrap();
    assert_eq!(decide["kind"], "decide");
    // A capability minted by a different actual transaction/factory must not
    // borrow its scope number, even when every durable identity is otherwise real.
    let factory = pg_workflow_tx_factory(
        &config,
        &crate::boot::DatabaseSessionFactory::new(pg.clone()),
    )
    .unwrap();
    let other_factory = pg_workflow_tx_factory(
        &config,
        &crate::boot::DatabaseSessionFactory::new(pg.clone()),
    )
    .unwrap();
    let saved = std::cell::RefCell::new(None);
    factory
        .run(false, &mut |tx| {
            let authority = delegated(tx, &decide, &verdict)?;
            *saved.borrow_mut() = Some(authority);
            Ok(Value::Null)
        })
        .unwrap();
    let next_recipe = config.resolve_recipe(author, "implement").unwrap();
    let unbound_factory = PgWorkflowTxFactory::new(
        crate::boot::native_transactions(pg.clone()),
        config.owner.clone(),
        config.allowed_projects.clone(),
    );
    let unbound = unbound_factory.run(false, &mut |tx| {
        tx.transition(forge_work::workflow_transition::WorkflowTransition::Plan {
            request: &request,
            recipe: &next_recipe,
            authority: saved.borrow().as_ref().unwrap(),
        })
    });
    assert!(matches!(
        unbound,
        Err(WorkError::Rejected { status: 503, .. })
    ));

    let mut bound_request = request.clone();
    bound_request.idempotency_key = "fused-rollback".into();
    let cross = other_factory.run(false, &mut |tx| {
        tx.project_lock("homelab")?;
        tx.transition(forge_work::workflow_transition::WorkflowTransition::Plan {
            request: &bound_request,
            recipe: &next_recipe,
            authority: saved.borrow().as_ref().unwrap(),
        })
    });
    assert!(matches!(
        cross,
        Err(WorkError::Rejected { status: 403, .. })
    ));
    for wrong in ["lease", "revision"] {
        let outcome = factory.run(false, &mut |tx| {
            tx.project_lock("homelab")?;
            let workflow = tx
                .workflow(
                    Uuid::parse_str(decide["workflow_id"].as_str().unwrap()).unwrap(),
                    true,
                )?
                .unwrap();
            let mut review = tx
                .workflow_review(
                    Uuid::parse_str(decide["workflow_review_id"].as_str().unwrap()).unwrap(),
                    true,
                )?
                .unwrap();
            let mut action = tx
                .action(
                    Uuid::parse_str(decide["action_id"].as_str().unwrap()).unwrap(),
                    true,
                )?
                .unwrap();
            if wrong == "lease" {
                action["lease_token"] = json!(Uuid::new_v4().to_string());
            } else {
                review["source_revision"] = json!(revision + 1);
            }
            let authority = forge_work::workflow::BoundDelegatedAuthority::new(
                tx, &workflow, &action, &review, &verdict,
            );
            tx.transition(forge_work::workflow_transition::WorkflowTransition::Plan {
                request: &bound_request,
                recipe: &next_recipe,
                authority: &authority,
            })
        });
        assert!(
            matches!(outcome, Err(WorkError::Rejected { status: 409, .. })),
            "{wrong}: {outcome:?}"
        );
    }
    for wrong in ["digest", "mode"] {
        let mut recipe = next_recipe.clone();
        if wrong == "digest" {
            recipe.digest = "0".repeat(64);
        } else {
            recipe.mode = "plan".into();
        }
        let refused = factory.run(false, &mut |tx| {
            let authority = delegated(tx, &decide, &verdict)?;
            tx.transition(forge_work::workflow_transition::WorkflowTransition::Plan {
                request: &bound_request,
                recipe: &recipe,
                authority: &authority,
            })
        });
        assert!(
            matches!(refused, Err(WorkError::Rejected { status: 403, .. })),
            "{wrong}: {refused:?}"
        );
    }
    // A later enclosing failure rolls back the task, decision, events and
    // immutable control receipt together; no independent connection can commit.
    let rolled_back = factory.run(false, &mut |tx| {
        let authority = delegated(tx, &decide, &verdict)?;
        tx.transition(forge_work::workflow_transition::WorkflowTransition::Plan {
            request: &bound_request,
            recipe: &next_recipe,
            authority: &authority,
        })?;
        Err(WorkError::rejected(409, "fixture_rollback"))
    });
    assert!(
        matches!(rolled_back,Err(WorkError::Rejected{status:409,ref code}) if code=="fixture_rollback")
    );
    runtime.block_on(async{let admin=cluster.connect("postgres").await.unwrap();let row=admin.query_one("SELECT status,mode,revision,(SELECT count(*) FROM forge_agent.coding_plan_decisions WHERE task_id=$1) AS decisions,(SELECT count(*) FROM forge_agent.coding_control_receipts WHERE task_id=$1) AS receipts FROM forge_agent.coding_tasks WHERE id=$1",&[&task]).await.unwrap();assert_eq!(row.get::<_,String>("status"),"awaiting_review");assert_eq!(row.get::<_,String>("mode"),"plan");assert_eq!(row.get::<_,i64>("revision"),revision);assert_eq!(row.get::<_,i64>("decisions"),0);assert_eq!(row.get::<_,i64>("receipts"),0);});
    flow.process(&decide).expect("normal delegated decision");
    let (status,mode,revision_after,phase,action_status)=runtime.block_on(async{let admin=cluster.connect("postgres").await.unwrap();let row=admin.query_one("SELECT t.status,t.mode,t.revision,w.phase,a.status AS action_status FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w ON w.workflow_id=t.workflow_id JOIN forge_agent.coding_workflow_actions a ON a.action_id=$2 WHERE t.id=$1",&[&task,&Uuid::parse_str(decide["action_id"].as_str().unwrap()).unwrap()]).await.unwrap();(row.get::<_,String>("status"),row.get::<_,String>("mode"),row.get::<_,i64>("revision"),row.get::<_,String>("phase"),row.get::<_,String>("action_status"))});
    assert_eq!(
        (
            status.as_str(),
            mode.as_str(),
            phase.as_str(),
            action_status.as_str()
        ),
        ("queued", "implement", "implement", "completed")
    );
    assert_eq!(revision_after, revision + 1);
    let mut replay = request.clone();
    replay.idempotency_key = format!("peer-{}", source["workflow_review_id"].as_str().unwrap());
    replay.note = verdict["summary"].as_str().unwrap().into();
    let replayed = store.plan_decide(&replay).unwrap();
    assert!(replayed.replayed);
    assert_eq!(
        replayed.recorded_receipt.as_ref().unwrap()["status"],
        "queued"
    );
    assert_eq!(
        replayed.recorded_receipt.as_ref().unwrap()["mode"],
        "implement"
    );

    flow.process(&decide).expect("normal delegated decision"); // exact completed job replay does not decide twice
    let implement = worker
        .claim("fused-fixture", incarnation, &[author.into()])
        .unwrap()
        .unwrap();
    assert_eq!(implement.mode, "implement");
    assert_eq!(implement.task_id, task.to_string());
    assert!(worker.read_plan(&implement).unwrap().is_some());
    publish(
        &mut worker,
        &mut reconciler,
        &implement,
        "Owned fixture implemented behavior; checks are independent.",
    );
    let reconciliation=runtime.block_on(async{cluster.connect("postgres").await.unwrap().query_one("SELECT receipt_id FROM forge_agent.coding_reconciliation_receipts WHERE task_id=$1 AND attempt_id=$2 ORDER BY created_at DESC LIMIT 1",&[&task,&implement.attempt_id]).await.unwrap().get::<_,Uuid>(0)});
    let review_id = worker
        .queue_review(&implement, reconciliation)
        .unwrap()
        .unwrap();
    assert!(Uuid::parse_str(&review_id).is_ok());
    // Synthetic check data belongs only to this owned fixture: it is not a
    // Jenkins receipt or deployment qualification and invokes no process/model.
    let checks = reconciler
        .call_json_params(
            "SELECT forge_coding_reconciler_api.review_claim($1)",
            &[&"fused-fixture-checks"],
        )
        .unwrap()
        .unwrap();
    assert_eq!(checks["review_id"], review_id);
    let candidate = "c".repeat(40);
    let checked=reconciler.review_finish(Uuid::parse_str(&review_id).unwrap(),Uuid::parse_str(checks["lease_token"].as_str().unwrap()).unwrap(),&json!({"disposition":"awaiting_review","candidate_commit":candidate,"gate_manifest_sha256":"e".repeat(64),"findings":[],"verification":{"checks_passed":true,"cleanup_confirmed":true,"integration_base":"a".repeat(40),"candidate_workspace_digest":"d".repeat(64),"toolchain":"owned fixture","checks":[{"check_id":"owned-fixture","status":"passed","head_sha":candidate}]},"summary":"Synthetic fixture checks"})).unwrap();
    assert_eq!(checked["status"], "awaiting_review");
    let implementation_revision = normal
        .service
        .dispatch(
            WorkDestination::Get,
            "fixture",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: task,
            },
            Some(1),
        )
        .unwrap()
        .1["event"]["task"]["revision"]
        .as_i64()
        .unwrap();
    let retry_request = forge_work::decision_requests::ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: task,
        expected_revision: implementation_revision,
        review_id: Uuid::parse_str(&review_id).unwrap(),
        decision: forge_work::decision_requests::ReviewDecision::RetryInfrastructure,
        agent_profile: None,
        note: "Owned append rollback fixture".into(),
        idempotency_key: "retry-rollback".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: None,
        actor: crate::work_common::coordinator_actor(),
    };
    let retry_authority = forge_work::workflow_ingress::BoundPreparationRetryAuthority {
        workflow_id: implement.workflow_id.unwrap(),
        task_id: task,
        attempt_id: implement.attempt_id,
        revision: implementation_revision,
        review_id: Uuid::parse_str(&review_id).unwrap(),
    };
    let retry_rollback = factory.run(false, &mut |tx| {
        assert_eq!(tx.max_review_no("homelab", task)?, Some(1));
        tx.update_workflow_review(
            Uuid::parse_str(decide["workflow_review_id"].as_str().unwrap()).unwrap(),
            &json!({"diagnostics":null}),
        )?;
        let receipt = tx.transition(
            forge_work::workflow_transition::WorkflowTransition::ReviewPreparation {
                request: &retry_request,
                authority: &retry_authority,
            },
        )?;
        assert_ne!(receipt["review_id"], review_id);
        Err(WorkError::rejected(409, "fixture_retry_rollback"))
    });
    assert!(
        matches!(retry_rollback,Err(WorkError::Rejected{status:409,ref code}) if code=="fixture_retry_rollback"),
        "{retry_rollback:?}"
    );

    let code_job = flow.claim("fused-coordinator").unwrap().unwrap();
    assert_eq!(code_job["kind"], "review");
    flow.process(&code_job).unwrap();
    let code_critic = critic_worker
        .claim(
            "fused-critic",
            critic_incarnation,
            &["codex-primary".into()],
        )
        .unwrap()
        .unwrap();
    let target = critic_worker
        .read_review_target(&code_critic)
        .unwrap()
        .unwrap();
    let source: Value = serde_json::from_str(target["target_json"].as_str().unwrap()).unwrap();
    assert_eq!(source["target_kind"], "code");
    let verdict = review_verdict(&target, &source);
    publish(
        &mut critic_worker,
        &mut reconciler,
        &code_critic,
        &serde_json::to_string(&verdict).unwrap(),
    );
    let code_decide = flow.claim("fused-coordinator").unwrap().unwrap();
    assert_eq!(code_decide["kind"], "decide");
    flow.process(&code_decide).unwrap();
    runtime.block_on(async{
        let admin=cluster.connect("postgres").await.unwrap();
        let row=admin.query_one("SELECT status,owner_decision FROM forge_agent.coding_reviews WHERE review_id=$1",&[&Uuid::parse_str(&review_id).unwrap()]).await.unwrap();
        assert_eq!(row.get::<_,String>("status"),"approved");
        let attestation:Value=row.get("owner_decision");assert_eq!(attestation["closed_by"],"peer_reviewer");assert_eq!(attestation["reviewer_task_id"],code_critic.task_id);assert_eq!(attestation["reviewer_attempt_id"],code_critic.attempt_id.to_string());
        assert_eq!(admin.query_one("SELECT count(*) FROM forge_agent.coding_publications WHERE review_id=$1 AND status='pending'",&[&Uuid::parse_str(&review_id).unwrap()]).await.unwrap().get::<_,i64>(0),1);
    });

    cluster.stop();
}

fn delegated(
    tx: &mut dyn WorkflowTx,
    job: &Value,
    verdict: &Value,
) -> Result<forge_work::workflow::BoundDelegatedAuthority, WorkError> {
    tx.project_lock("homelab")?;
    let workflow = tx
        .workflow(
            Uuid::parse_str(job["workflow_id"].as_str().unwrap()).unwrap(),
            true,
        )?
        .unwrap();
    let review = tx
        .workflow_review(
            Uuid::parse_str(job["workflow_review_id"].as_str().unwrap()).unwrap(),
            true,
        )?
        .unwrap();
    let action = tx
        .action(
            Uuid::parse_str(job["action_id"].as_str().unwrap()).unwrap(),
            true,
        )?
        .unwrap();
    Ok(forge_work::workflow::BoundDelegatedAuthority::new(
        tx, &workflow, &action, &review, verdict,
    ))
}

fn review_verdict(target: &Value, source: &Value) -> Value {
    json!({"version":1,"workflow_id":source["workflow_id"],"workflow_review_id":source["workflow_review_id"],"target_kind":source["target_kind"],"source_task_id":source["source_task_id"],"source_attempt_id":source["source_attempt_id"],"source_result_sha256":source["source_result_sha256"],"source_revision":source["source_revision"],"context_sha256":target["target_sha256"],"decision":"approve","summary":"Owned independent review accepts the source","findings":[],"attested_finding_ids":[]})
}
