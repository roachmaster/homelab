//! Explicit per-assignment native roles through the real catalog/admission ports.
//! All database writes belong to owned disposable fixtures, never a live service.
use super::*;
use crate::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_work::work_api::{decode, WorkCommand, WorkDestination};

pub(super) fn config() -> WorkApiConfig {
    forge_work::work_config::parse_work_config(&json!({
        "owner":"repair-fixture", "allowed_projects":["homelab"],
        "allowed_modes":["plan","review","implement"],
        "profiles":{
            "grok-primary":{"backend":"grok","model":"fixture","resource_profile":"forge-coding-v10","branch":"feature/grok","execution_enabled":true},
            "agy-primary":{"backend":"antigravity","model":"fixture","resource_profile":"forge-coding-agy-unattended-v1","branch":"feature/agy"},
            "codex-author":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10","branch":"feature/codex"},
            "codex-primary":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10"}
        },
        "project_workflows":{"homelab":{
            "author_profile":"grok-primary", "reviewer_profile":"codex-primary",
            "additional_author_profiles":["agy-primary"]
        }}
    })).unwrap()
}

#[test]
fn opted_catalog_registers_distinct_author_ids_and_normal_admission_fences_them() {
    if !pg16_available() {
        assert_ne!(
            std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref(),
            Ok("1")
        );
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut cluster = DisposablePostgresCluster::start().unwrap();
    let config = config();
    let mut pg = PgConfig::new(&config.owner);
    pg.host = cluster.root.to_string_lossy().into_owned();
    pg.user = "forge_agent".into();
    let normal = create_work_service(&config, &pg).unwrap();
    let read = |command| {
        normal
            .service
            .dispatch(WorkDestination::Catalog, "fixture", command, None)
            .unwrap()
            .1
    };
    let legacy = read(WorkCommand::Catalog);
    let legacy_project = &legacy["event"]["projects"][0];
    assert!(legacy_project.get("workflow_options").is_none());
    let count = || {
        runtime.block_on(async {
        cluster.connect("postgres").await.unwrap().query_one(
            "SELECT count(*) FROM forge_agent.coding_identity_catalog WHERE owner_id='repair-fixture' AND kind='workflow_policy'", &[]
        ).await.unwrap().get::<_, i64>(0)
    })
    };
    assert_eq!(
        count(),
        1,
        "legacy read does not register unrequested options"
    );
    let opted = read(
        decode(
            WorkDestination::Catalog,
            "fixture",
            &json!({
                "kind":"work_catalog","request_id":"fixture","workflow_options_version":1
            }),
        )
        .unwrap(),
    );
    let project = &opted["event"]["projects"][0];
    assert_eq!(project["workflow"], legacy_project["workflow"]);
    let default = &project["workflow"];
    let extra = &project["workflow_options"][0];
    assert_eq!(project["workflow_options"].as_array().unwrap().len(), 1);
    assert_eq!(extra["author_profile"], "agy-primary");
    assert_eq!(extra["reviewer_profile"], default["reviewer_profile"]);
    assert_ne!(extra["policy_id"], default["policy_id"]);
    assert_ne!(extra["policy_digest"], default["policy_digest"]);
    assert_eq!(count(), 2);
    assert_eq!(read(WorkCommand::CatalogWithWorkflowOptions), opted);
    assert_eq!(count(), 2);
    for (author, policy, key) in [
        ("agy-primary", extra, "agy-assignment"),
        ("grok-primary", default, "grok-assignment"),
    ] {
        let mut body = json!({"kind":"work_submit","request_id":"fixture","project_alias":"homelab",
            "base_revision":"a".repeat(40),"mode":"plan","agent_profile":author,
            "prompt":"Bound selected-author implementation plan","acceptance_criteria":"Independent review",
            "idempotency_key":key,"workflow_policy_id":policy["policy_id"]});
        let submit = |body: &Value| {
            normal.service.dispatch(
                WorkDestination::Submit,
                "fixture",
                decode(WorkDestination::Submit, "fixture", body).unwrap(),
                None,
            )
        };
        let response = submit(&body).unwrap().1;
        assert_eq!(response["event"]["status"], "queued");
        let task = Uuid::parse_str(response["event"]["task_id"].as_str().unwrap()).unwrap();
        assert_eq!(
            submit(&body).unwrap().1["event"]["task_id"],
            task.to_string()
        );
        body.as_object_mut().unwrap().remove("workflow_policy_id");
        body["workflow_policy_digest"] = policy["policy_digest"].clone();
        assert_eq!(
            submit(&body).unwrap().1["event"]["task_id"],
            task.to_string()
        );
        runtime.block_on(async {
            let admin=cluster.connect("postgres").await.unwrap();
            let row=admin.query_one("SELECT t.agent_profile,w.snapshot,i.workflow_policy_id,c.subject,(SELECT count(*) FROM forge_agent.coding_attempts a WHERE a.task_id=t.id) AS attempts FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w USING(workflow_id) JOIN forge_agent.coding_task_identities i ON (i.owner_id,i.project_alias,i.task_id)=(t.owner_id,t.project_alias,t.id) JOIN forge_agent.coding_identity_catalog c ON c.identity_id=i.workflow_policy_id WHERE t.id=$1",&[&task]).await.unwrap();
            assert_eq!(row.get::<_,String>("agent_profile"),author);
            let snapshot:Value=row.get("snapshot");
            assert_eq!(snapshot["author_profile"],author);
            assert_eq!(snapshot["reviewer_profile"],"codex-primary");
            assert_eq!(snapshot["policy_digest"],policy["policy_digest"]);
            assert_eq!(row.get::<_,i64>("attempts"),0);
            assert_eq!(row.get::<_,Uuid>("workflow_policy_id").to_string(),policy["policy_id"].as_str().unwrap());
            assert_eq!(row.get::<_,String>("subject"),if author=="agy-primary" {"policy:author:agy-primary"}else{"policy"});
        });
        body.as_object_mut()
            .unwrap()
            .remove("workflow_policy_digest");
        body["workflow_policy_id"] = if author == "agy-primary" {
            default["policy_id"].clone()
        } else {
            extra["policy_id"].clone()
        };
        body["idempotency_key"] = json!(format!("wrong-{key}"));
        assert!(matches!(
            submit(&body),
            Err(WorkError::Rejected { status: 409, .. })
        ));
    }
    runtime.block_on(async {
        let admin=cluster.connect("postgres").await.unwrap();
        assert_eq!(admin.query_one("SELECT count(*) FROM forge_agent.coding_tasks WHERE idempotency_key LIKE 'wrong-%'",&[]).await.unwrap().get::<_,i64>(0),0);
        assert_eq!(admin.query_one("SELECT count(*) FROM forge_agent.coding_workflows",&[]).await.unwrap().get::<_,i64>(0),2);
    });
    assert_eq!(
        read(WorkCommand::CatalogWithWorkflowOptions)["event"]["projects"],
        opted["event"]["projects"]
    );
    assert_eq!(
        count(),
        2,
        "mixed-author admissions preserve both identity generations"
    );
    let mut default_only = config.clone();
    default_only.project_workflows[0]
        .1
        .additional_author_profiles
        .clear();
    let legacy_service = create_work_service(&default_only, &pg).unwrap();
    let only = legacy_service
        .service
        .dispatch(
            WorkDestination::Catalog,
            "fixture",
            WorkCommand::CatalogWithWorkflowOptions,
            None,
        )
        .unwrap()
        .1;
    assert!(only["event"]["projects"][0]
        .get("workflow_options")
        .is_none());
    cluster.stop();
}
