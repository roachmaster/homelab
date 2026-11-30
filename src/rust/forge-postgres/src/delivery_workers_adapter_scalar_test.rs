use super::*;
use serde_json::json;

#[test]
fn lease_generation_matches_positive_sql_integer_without_truncation() {
    let mut job = json!({"post_merge_id":Uuid::new_v4().to_string(),"lease_token":Uuid::new_v4().to_string(),"generation":1});
    assert_eq!(delivery_lease(&job, "post_merge_id").unwrap().1, 1);
    job["generation"] = json!(i32::MAX);
    assert_eq!(delivery_lease(&job, "post_merge_id").unwrap().1, i32::MAX);
    for bad in [
        Value::Null,
        json!(true),
        json!(-1),
        json!(0),
        json!(i64::from(i32::MAX) + 1),
        json!(i64::MAX),
        json!(1.5),
    ] {
        job["generation"] = bad;
        assert!(delivery_lease(&job, "post_merge_id").is_err());
    }
}

#[cfg(feature = "test-support")]
#[test]
fn terminal_merge_retry_settlement_decodes_integer_in_its_transaction() {
    use crate::pg_fixture::{pg16_available, DisposablePostgresCluster};
    if !pg16_available() {
        assert!(std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref() != Ok("1"));
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(cluster.admin_exec(&[
        r#"INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
        VALUES('fixture','homelab','ef9990ba-a143-4807-9fa3-c8c0302bc601','retry-scalar',repeat('a',64),repeat('b',40),'plan','muse-db-primary','Fixture','Fixture','Fixture',
        jsonb_build_object('version',2,'backend','muse','model','external-runner','resource_profile','forge-external-db-v1','mode','plan','generation_token_limit',NULL,'policy_digest',repeat('a',64)),repeat('a',64),'queued',1,false)"#,
        "INSERT INTO forge_agent.coding_workflows(workflow_id,owner_id,project_alias,root_task_id,policy_digest,snapshot,phase,enabled) VALUES('ed44ba76-c5e3-4165-b7dc-77fe715acfe1','fixture','homelab','ef9990ba-a143-4807-9fa3-c8c0302bc601',repeat('a',64),'{}','escalated',false)",
        "SELECT set_config('forge.coding_owner','fixture',true)",
        "SELECT forge_agent.retry_event_observe('homelab','native_workflow','ed44ba76-c5e3-4165-b7dc-77fe715acfe1','infrastructure','fixture-source',repeat('c',64))",
    ],false)).unwrap();
    let config = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new("fixture")
    };
    let mut session = PgSession::connect(config).unwrap();
    let before = runtime.block_on(async {
        cluster
            .connect("postgres")
            .await
            .unwrap()
            .query_one("SELECT status FROM forge_agent.coding_retry_events", &[])
            .await
            .unwrap()
            .get::<_, String>(0)
    });
    assert_eq!(before, "open");
    // Exactly the helper invoked inside normal merge_finish/handoff. Decode
    // failure must not roll back its integer-returning settlement operation.
    session
        .in_tx(|tx| {
            resolve_open_native_retries(
                tx,
                Some("homelab"),
                Some("ed44ba76-c5e3-4165-b7dc-77fe715acfe1"),
            )
        })
        .unwrap();
    let after = runtime.block_on(async {
        cluster
            .connect("postgres")
            .await
            .unwrap()
            .query_one("SELECT status FROM forge_agent.coding_retry_events", &[])
            .await
            .unwrap()
            .get::<_, String>(0)
    });
    assert_eq!(after, "resolved");
    session
        .in_tx(|tx| {
            resolve_open_native_retries(
                tx,
                Some("homelab"),
                Some("ed44ba76-c5e3-4165-b7dc-77fe715acfe1"),
            )
        })
        .unwrap();
}
