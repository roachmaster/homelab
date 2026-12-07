//! Native gate compatibility through the real, socket-only SQL fixture.
#![cfg(feature = "test-support")]
use forge_postgres::pg_fixture::{pg16_available, sql_dir, DisposablePostgresCluster};
use forge_work::publication::ci_contract::CiGateContractFactory;
use serde_json::{json, Value};

fn evidence(profile: &str) -> (Value, Value) {
    let plan = CiGateContractFactory::new(profile)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let request = json!({"action_id":"123e4567-e89b-42d3-a456-426614174000",
        "prepare_action_id":"123e4567-e89b-52d3-a456-426614174004",
        "workflow_id":"123e4567-e89b-42d3-a456-426614174001",
        "project_alias":"homelab","candidate_commit":"a".repeat(40),"candidate_tree":"b".repeat(40),
        "integration_base":"a".repeat(40),"gate_manifest_sha256":format!("{profile}:main"),
        "branch_scope":"main","source_branch":"main","verification_profile":profile,
        "correlation_id":"123e4567-e89b-42d3-a456-426614174002"});
    let mut receipt = request.clone();
    for key in ["prepare_action_id", "integration_base", "source_branch"] {
        receipt.as_object_mut().unwrap().remove(key);
    }
    let checks: Vec<Value> = plan
        .checks
        .iter()
        .enumerate()
        .map(|(index, argv)| json!({"index":index,"argv":argv,"returncode":0}))
        .collect();
    receipt["version"] = json!(plan.result_version());
    receipt["result_version"] = json!(plan.result_version());
    receipt["expected_main"] = json!("a".repeat(40));
    receipt["provider"] = json!("jenkins");
    receipt["result"] = json!("SUCCESS");
    receipt["cleanup_confirmed"] = json!(true);
    receipt["coverage"] = plan.coverage().unwrap();
    receipt["checks"] = json!(checks);
    for key in ["bundle_sha256", "check_receipt_sha256", "log_sha256"] {
        receipt[key] = json!("c".repeat(64));
    }
    if profile.ends_with("v3") || profile.ends_with("v4") {
        let witness = forge_work::publication::ci_phases::event_stage_evidence_for_profile(
            profile,
            "main",
            &receipt["checks"],
            None,
        )
        .unwrap();
        for key in ["phase_results", "passed_kinds", "failure_kind"] {
            receipt[key] = witness[key].clone();
        }
    }
    (request, receipt)
}

#[test]
fn native_v4_and_historical_main_receipts_require_their_actual_closed_commands() {
    if !pg16_available() {
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut cluster = DisposablePostgresCluster::start().unwrap();
            let client = cluster.connect("postgres").await.unwrap();
            client
                .batch_execute("SET ROLE forge_agent_owner")
                .await
                .unwrap();
            for profile in [
                "forge-sdlc-jenkins-v2",
                "forge-sdlc-jenkins-v3",
                "forge-sdlc-jenkins-v4",
            ] {
                let (request, receipt) = evidence(profile);
            let request_valid=client.query_one("SELECT forge_agent.delivery_request_valid($1::jsonb,($1::jsonb->>'action_id')::uuid,($1::jsonb->>'workflow_id')::uuid,'homelab',$2,$3,($1::jsonb->>'correlation_id')::uuid)", &[&request,&"a".repeat(40),&"b".repeat(40)]).await.unwrap();
            assert!(request_valid.get::<_,bool>(0),"exact request refused: {profile}");
                let row = client
                    .query_one(
                        "SELECT forge_agent.delivery_main_receipt_valid($1,$2,$3)",
                        &[&request, &receipt, &"a".repeat(40)],
                    )
                    .await
                    .unwrap();
                assert!(row.get::<_, bool>(0), "exact {profile} receipt refused");
            }
            let (request, receipt) = evidence("forge-sdlc-jenkins-v4");
            for mutation in [
                "legacy_argv",
                "legacy_script_tests",
                "wrong_version",
                "legacy_coverage",
                "partial",
                "failure_kind",
            ] {
                let mut changed = receipt.clone();
                match mutation {
                    "legacy_argv" => {
                        changed["checks"][45]["argv"] = json!([
                            "/usr/bin/python3",
                            "-B",
                            "src/resources/deploy/mission-control/backend-suites.py",
                            "--scope",
                            "main"
                        ])
                    }
                    "legacy_script_tests" => {
                        changed["checks"][1]["argv"] = json!([
                            "/usr/bin/python3",
                            "-B",
                            "-m",
                            "unittest",
                            "discover",
                            "-s",
                            "src/rust/scripts/tests",
                            "-v"
                        ])
                    }
                    "wrong_version" => changed["result_version"] = json!(3),
                    "legacy_coverage" => changed["coverage"]["backend_suites"] = json!("all_four"),
                    "partial" => {
                        changed["checks"].as_array_mut().unwrap().pop();
                    }
                    _ => changed["failure_kind"] = json!("tests"),
                }
                let row = client
                    .query_one(
                        "SELECT forge_agent.delivery_main_receipt_valid($1,$2,$3)",
                        &[&request, &changed, &"a".repeat(40)],
                    )
                    .await
                    .unwrap();
                assert!(!row.get::<_, bool>(0), "accepted {mutation}");
            }
            let row = client
                .query_one(
                    "SELECT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=55)",
                    &[],
                )
                .await
                .unwrap();
            assert!(!row.get::<_, bool>(0));
            cluster.apply_and_verify().unwrap();
            // The strict M56 verifier must reject even a semantically harmless body change.
            let signature = "forge_agent.delivery_main_receipt_valid(jsonb,jsonb,text)";
            let row = client
                .query_one("SELECT pg_get_functiondef($1::text::regprocedure)", &[&signature])
                .await
                .unwrap();
            let definition: String = row.get(0);
            let changed = definition.replacen(" SELECT", " -- drift\n SELECT", 1);
            client.batch_execute(&changed).await.unwrap();
            let (status, _out, err) = cluster
                .run_sql_script(
                    &sql_dir().join("management/verify-native-ci-v4.sql"),
                    "postgres",
                )
                .unwrap();
            assert_ne!(status, 0);
            assert!(err.contains("Native v4 source/security drift"));
            client.batch_execute(&definition).await.unwrap();
            cluster.apply_and_verify().unwrap();

            // The strict M59 verifier must reject even a semantically harmless body change on v4.
            let m59_signature = "forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)";
            let row = client
                .query_one(
                    "SELECT pg_get_functiondef($1::text::regprocedure)",
                    &[&m59_signature],
                )
                .await
                .unwrap();
            let m59_definition: String = row.get(0);
            let m59_changed = m59_definition.replacen(" SELECT", " -- m59-drift\n SELECT", 1);
            client.batch_execute(&m59_changed).await.unwrap();
            let (status, _out, err) = cluster
                .run_sql_script(
                    &sql_dir().join("management/verify-native-ci-v4-script-tests.sql"),
                    "postgres",
                )
                .unwrap();
            assert_ne!(status, 0);
            assert!(err.contains("M59 source/security drift"));
            client.batch_execute(&m59_definition).await.unwrap();
            cluster.apply_and_verify().unwrap();
            cluster.stop();
        });
}

#[test]
fn hosted_cleanup_confirmed_enforced_by_m58() {
    if !pg16_available() {
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut cluster = DisposablePostgresCluster::start().unwrap();
            let mut client = cluster.connect("postgres").await.unwrap();
            client
                .batch_execute("SET ROLE forge_agent_owner")
                .await
                .unwrap();

            // Strict M58 source/security verifier must reject body drift and pass after restore.
            let signature = "forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)";
            let row = client
                .query_one("SELECT pg_get_functiondef($1::text::regprocedure)", &[&signature])
                .await
                .unwrap();
            let definition: String = row.get(0);
            let changed = definition.replacen(" SELECT", " -- m58-drift\n SELECT", 1);
            client.batch_execute(&changed).await.unwrap();
            let (status, _out, err) = cluster
                .run_sql_script(
                    &sql_dir().join("management/verify-hosted-cleanup-confirmed.sql"),
                    "postgres",
                )
                .unwrap();
            assert_ne!(status, 0);
            assert!(err.contains("M58 source/security drift"));
            client.batch_execute(&definition).await.unwrap();
            cluster.apply_and_verify().unwrap();

            // Runtime enforcement: phase='hosted' with hosted_status='passed' fails closed unless cleanup_confirmed = true.
            let candidate = "c".repeat(40);
            let tx = client.transaction().await.unwrap();
            tx.batch_execute(
                r#"
                SET LOCAL forge.coding_owner = 'fixture';
                INSERT INTO forge_agent.coding_review_policy(owner_id, project_alias, required_hosted_checks)
                VALUES ('fixture', 'homelab', ARRAY['check'])
                ON CONFLICT (owner_id, project_alias) DO UPDATE SET required_hosted_checks = ARRAY['check'];
                INSERT INTO forge_agent.coding_tasks(
                    owner_id, project_alias, id, idempotency_key, intent_digest, base_revision,
                    mode, agent_profile, title, prompt, acceptance_criteria, pinned_recipe,
                    recipe_digest, status, revision, review_required
                ) VALUES (
                    'fixture', 'homelab', '10000000-0000-4000-8000-000000000001',
                    'm58-task', repeat('a', 64), repeat('b', 40),
                    'implement', 'codex', 'M58 hosted test', 'Prompt', 'Criteria',
                    jsonb_build_object(
                        'version', 2, 'backend', 'codex', 'model', 'gpt-5',
                        'resource_profile', 'forge-coding-v10', 'mode', 'implement',
                        'generation_token_limit', NULL, 'policy_digest', repeat('a', 64)
                    ),
                    repeat('a', 64), 'awaiting_review', 2, true
                );
                INSERT INTO forge_agent.coding_attempts(
                    owner_id, project_alias, task_id, attempt_id, attempt_no, attempt_token,
                    agent_profile, pinned_recipe, recipe_digest, worker_role, worker_id,
                    worker_incarnation, unit_name, phase, reservation_active, deadline_at
                ) VALUES (
                    'fixture', 'homelab', '10000000-0000-4000-8000-000000000001',
                    '20000000-0000-4000-8000-000000000002', 1, '20000000-0000-4000-8000-000000000003',
                    'codex',
                    jsonb_build_object(
                        'version', 2, 'backend', 'codex', 'model', 'gpt-5',
                        'resource_profile', 'forge-coding-v10', 'mode', 'implement',
                        'generation_token_limit', NULL, 'policy_digest', repeat('a', 64)
                    ),
                    repeat('a', 64), 'forge_coding_worker', 'w1',
                    '20000000-0000-4000-8000-000000000004',
                    'forge-coding-' || repeat('a', 32), 'stopped', false,
                    clock_timestamp() + interval '1 hour'
                );
                UPDATE forge_agent.coding_tasks
                SET latest_attempt_id = '20000000-0000-4000-8000-000000000002'
                WHERE id = '10000000-0000-4000-8000-000000000001';
                INSERT INTO forge_agent.coding_reconciliation_receipts(
                    receipt_id, owner_id, project_alias, task_id, attempt_id, task_revision,
                    workspace_digest, stop_proof, reconciled_by
                ) VALUES (
                    '30000000-0000-4000-8000-000000000003', 'fixture', 'homelab',
                    '10000000-0000-4000-8000-000000000001', '20000000-0000-4000-8000-000000000002',
                    2, repeat('a', 64),
                    jsonb_build_object(
                        'unit_name', 'forge-coding-' || repeat('a', 32),
                        'scope_stopped', true,
                        'source', 'systemd',
                        'checked_at', '2026-01-01T00:00:00Z'
                    ),
                    'forge_coding_reconciler'
                );
                INSERT INTO forge_agent.coding_publications(
                    publication_id, owner_id, project_alias, task_id, attempt_id,
                    reconciliation_receipt_id, base_revision, workspace_digest,
                    status, branch, commit_sha, pr_url
                ) VALUES (
                    '40000000-0000-4000-8000-000000000004', 'fixture', 'homelab',
                    '10000000-0000-4000-8000-000000000001', '20000000-0000-4000-8000-000000000002',
                    '30000000-0000-4000-8000-000000000003', repeat('b', 40), repeat('a', 64),
                    'published', 'forge/m58-hosted', repeat('c', 40),
                    'https://github.com/lrocha/homelab/pull/1'
                );
                INSERT INTO forge_agent.coding_reviews(
                    review_id, owner_id, project_alias, task_id, attempt_id,
                    reconciliation_receipt_id, base_revision, workspace_digest,
                    parent_result_sha256, source_revision, review_no, status,
                    worker_id, lease_token, lease_expires_at, candidate_commit,
                    gate_manifest_sha256, phase, source_publication_id
                ) VALUES (
                    '50000000-0000-4000-8000-000000000005', 'fixture', 'homelab',
                    '10000000-0000-4000-8000-000000000001', '20000000-0000-4000-8000-000000000002',
                    '30000000-0000-4000-8000-000000000003', repeat('b', 40), repeat('a', 64),
                    repeat('d', 64), 2, 1, 'checking',
                    'r1', '60000000-0000-4000-8000-000000000006',
                    clock_timestamp() + interval '10 minutes', repeat('c', 40),
                    repeat('e', 64), 'hosted', '40000000-0000-4000-8000-000000000004'
                );
                "#,
            )
            .await
            .unwrap();

            for cleanup in [None, Some(false)] {
                let mut verification = json!({
                    "hosted": true,
                    "hosted_status": "passed",
                    "checks": [{"name": "check", "head_sha": candidate, "status": "success"}],
                });
                if let Some(flag) = cleanup {
                    verification["cleanup_confirmed"] = json!(flag);
                }
                let outcome = json!({
                    "disposition": "awaiting_review",
                    "candidate_commit": candidate,
                    "gate_manifest_sha256": "e".repeat(64),
                    "verification": verification,
                });
                tx.batch_execute("SAVEPOINT m58_neg").await.unwrap();
                let err = tx
                    .query_one(
                        "SELECT forge_coding_reconciler_api.review_finish('50000000-0000-4000-8000-000000000005'::uuid, '60000000-0000-4000-8000-000000000006'::uuid, $1::jsonb)",
                        &[&outcome],
                    )
                    .await
                    .expect_err("hosted approval without cleanup_confirmed=true must fail");
                assert_eq!(
                    err.as_db_error().map(|db| db.message()),
                    Some("Hosted cleanup not confirmed")
                );
                tx.batch_execute("ROLLBACK TO SAVEPOINT m58_neg").await.unwrap();
                let count: i64 = tx
                    .query_one(
                        "SELECT count(*) FROM forge_agent.coding_hosted_checks WHERE publication_id = '40000000-0000-4000-8000-000000000004'::uuid",
                        &[],
                    )
                    .await
                    .unwrap()
                    .get(0);
                assert_eq!(count, 0, "record_hosted_checks must not run on unconfirmed cleanup");
            }

            let ok_outcome = json!({
                "disposition": "awaiting_review",
                "candidate_commit": candidate,
                "gate_manifest_sha256": "e".repeat(64),
                "cleanup_confirmed": true,
                "verification": {
                    "hosted": true,
                    "hosted_status": "passed",
                    "cleanup_confirmed": true,
                    "checks": [{"name": "check", "head_sha": candidate, "status": "success"}],
                },
            });
            let receipt: Value = tx
                .query_one(
                    "SELECT forge_coding_reconciler_api.review_finish('50000000-0000-4000-8000-000000000005'::uuid, '60000000-0000-4000-8000-000000000006'::uuid, $1::jsonb)",
                    &[&ok_outcome],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(receipt["status"], json!("hosted_green"));
            let row = tx
                .query_one(
                    "SELECT status, verification->'cleanup_confirmed' FROM forge_agent.coding_reviews WHERE review_id = '50000000-0000-4000-8000-000000000005'::uuid",
                    &[],
                )
                .await
                .unwrap();
            assert_eq!(row.get::<_, String>(0), "approved");
            assert_eq!(row.get::<_, Value>(1), json!(true));
            tx.rollback().await.unwrap();
            cluster.stop();
        });
}
