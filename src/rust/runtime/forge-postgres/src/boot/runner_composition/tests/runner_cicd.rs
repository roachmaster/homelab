//! Owned CI/CD read fixtures exercise the normal read API; they are not CI
//! qualification receipts and never change any live task/build status.
use super::*;
use crate::pg_fixture::DisposablePostgresCluster;
use forge_work::work_api::{WorkCommand, WorkDestination};

pub(super) struct ReadFixture<'a> {
    pub cluster: &'a DisposablePostgresCluster,
    pub runtime: &'a tokio::runtime::Runtime,
    pub service: &'a Arc<WorkApiService>,
    pub pg: &'a PgConfig,
    pub task: Uuid,
    pub workflow: Uuid,
    pub lineage: Uuid,
}

fn log(
    scope: &ReadFixture<'_>,
    correlation: Uuid,
    action: Uuid,
    phase: &str,
    cursor: Option<String>,
    limit: i64,
) -> Result<Value, WorkError> {
    scope
        .service
        .dispatch(
            WorkDestination::CicdStageLog,
            "fixture",
            WorkCommand::CicdStageLog {
                project_alias: "homelab".into(),
                task_id: scope.task,
                correlation_id: correlation,
                action_id: action,
                stage_id: phase.into(),
                view: "console".into(),
                cursor,
                limit_bytes: limit,
            },
            Some(1),
        )
        .map(|(_, body)| body)
}

pub(super) fn exercise(scope: ReadFixture<'_>) {
    let main_action = Uuid::new_v4();
    let correlation = scope.runtime.block_on(async {
        scope
            .cluster
            .connect("postgres")
            .await
            .unwrap()
            .query_one(
                "SELECT correlation_id FROM forge_agent.coding_tasks WHERE id=$1",
                &[&scope.task],
            )
            .await
            .unwrap()
            .get::<_, Uuid>(0)
    });
    scope.runtime.block_on(async {
        let admin = scope.cluster.connect("postgres").await.unwrap();
        admin.execute("INSERT INTO forge_agent.agent_branch_state(owner_id,project_alias,agent_profile,branch_name,branch_scope,reservation_status,active_scope_kind,active_scope_id,active_root_task_id,active_task_id,reserved_at,reservation_epoch) VALUES($1,'homelab','codex-author','feature/codex',$2,'active','native_workflow',$3,$4,$4,clock_timestamp(),1)",&[&scope.pg.owner,&forge_work::worker::agent_branch::branch_scope_for_branch("feature/codex").unwrap(),&scope.workflow,&scope.task]).await.unwrap();
        admin.execute("INSERT INTO forge_agent.delivery_ledger(verification_id,owner_id,project_alias,source_kind,workflow_id,root_task_id,transport_scope_id,correlation_id,commit_sha,tree_sha,lineage_id) VALUES($1,$2,'homelab','native',$3,$4,$3,$5,$6,$7,$8)",&[&main_action,&scope.pg.owner,&scope.workflow,&scope.task,&Uuid::new_v4(),&"c".repeat(40),&"d".repeat(40),&scope.lineage]).await.unwrap();
        admin.execute("INSERT INTO forge_agent.delivery_operations(verification_id,owner_id,project_alias,kind) VALUES($1,$2,'homelab','verify')",&[&main_action,&scope.pg.owner]).await.unwrap();
    });

    assert!(matches!(
        log(
            &scope,
            Uuid::new_v4(),
            main_action,
            "main_bound",
            None,
            32768
        ),
        Err(WorkError::Rejected { status: 403, .. })
    ));
    assert!(matches!(
        log(&scope, correlation, main_action, "main_bound", None, 32768),
        Err(WorkError::NotFound { .. }) | Err(WorkError::Rejected { status: 404, .. })
    ));

    let (_, opened) = scope
        .service
        .dispatch(
            WorkDestination::Get,
            "fixture",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: scope.task,
            },
            Some(1),
        )
        .unwrap();
    let cicd = &opened["event"]["task"]["correlation_cicd"];
    assert_eq!(
        cicd["branch_state"]["active_scope_id"],
        scope.workflow.to_string()
    );
    assert_eq!(cicd["waiting_on_branch_owner"], false);

    let (_, catalog) = scope
        .service
        .dispatch(
            WorkDestination::Catalog,
            "fixture",
            WorkCommand::Catalog,
            Some(1),
        )
        .unwrap();
    assert_eq!(catalog["event"]["kind"], "work_catalog");
    let standalone=forge_work::work_config::parse_work_config(&json!({"owner":scope.pg.owner,"allowed_projects":["homelab"],"allowed_modes":["plan","review","implement"],"profiles":{"codex-author":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10","branch":"feature/codex"}}})).unwrap();
    let service = create_work_service(&standalone, scope.pg).unwrap();
    let command=forge_work::work_api::decode(WorkDestination::Submit,"fixture",&json!({"kind":"work_submit","request_id":"fixture","project_alias":"homelab","base_revision":"a".repeat(40),"mode":"implement","agent_profile":"codex-author","prompt":"Owned pending review read","acceptance_criteria":"Do not offer unverified acceptance","idempotency_key":"pending-review-read"})).unwrap();
    let (_, queued) = service
        .service
        .dispatch(WorkDestination::Submit, "fixture", command, None)
        .unwrap();
    let task = Uuid::parse_str(queued["event"]["task_id"].as_str().unwrap()).unwrap();
    let (_, detail) = service
        .service
        .dispatch(
            WorkDestination::Get,
            "fixture",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: task,
            },
            None,
        )
        .unwrap();
    let review = &detail["event"]["task"]["review"];
    assert_eq!(review["stage"], "waiting_for_result");
    assert_eq!(review["required_hosted_green"], false);
    assert_eq!(review["can_accept"], false);
    assert_eq!(review["can_repair"], false);
}
