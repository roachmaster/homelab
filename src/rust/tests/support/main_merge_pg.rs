//! Approved publications and the scoped PostgreSQL stores used by the installed main worker.
use forge_postgres::{
    external_delivery_adapter::PgExternalDeliveryStoreFactory,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_work::publication::external_delivery::ExternalDeliveryStorePort;

const GRANTS: &str = r#"
INSERT INTO forge_external_workflow.delivery_grants(worker_role,owner_id,project_alias,enabled)
VALUES('forge_coding_reconciler','fixture','homelab',true);
INSERT INTO forge_external_agent.scope_grants(external_role,owner_id,project_alias,profile_alias,enabled)
VALUES('forge_agent','fixture','homelab','muse-db-primary',true);
"#;
pub(crate) const TASKS: &str = r#"
INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,
 mode,agent_profile,title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
SELECT 'fixture','homelab',gen_random_uuid(),name,repeat('a',64),repeat('b',40),'plan','muse-db-primary',
 name,'Fixture prompt','Fixture acceptance',jsonb_build_object('version',2,'backend','muse','model',
 'external-runner','resource_profile','forge-external-db-v1','mode','plan','generation_token_limit',
 NULL,'policy_digest',repeat('a',64)),repeat('a',64),'queued',1,false FROM unnest($1::text[]) AS tasks(name);
"#;
const WORKFLOWS: &str = r#"
INSERT INTO forge_external_workflow.workflows(owner_id,project_alias,root_task_id,active_task_id,author_profile,
 reviewer_profile,policy_digest,snapshot,phase)
SELECT owner_id,project_alias,id,id,agent_profile,'codex-reviewer',repeat('a',64),'{}','merging'
 FROM forge_agent.coding_tasks WHERE owner_id='fixture';
"#;
const ACTIONS: &str = r#"
INSERT INTO forge_external_workflow.actions(workflow_id,owner_id,project_alias,workflow_revision,kind,source_key,intent)
SELECT w.workflow_id,w.owner_id,w.project_alias,w.revision,'merge',t.title,jsonb_build_object('fixture',t.title,
 'candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),'integration_base',repeat('b',40),
 'gate_manifest_sha256',repeat('e',64),'verification',jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,
    'candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),'gate_manifest_sha256',repeat('e',64)))
 FROM forge_external_workflow.workflows w JOIN forge_agent.coding_tasks t ON t.id=w.root_task_id;
"#;

pub(crate) struct Fixture {
    pub(crate) store: PgExternalDeliveryStoreFactory,
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) cluster: DisposablePostgresCluster,
}
impl Fixture {
    pub(crate) fn start(publications: &[&str]) -> Option<Self> {
        Self::with_workflows(publications, ACTIONS)
    }
    /// Seed the reviewed inputs and let the caller choose the initial delivery state.
    pub(crate) fn with_workflows(publications: &[&str], initial: &str) -> Option<Self> {
        if !pg16_available() {
            return None;
        }
        let cluster = DisposablePostgresCluster::start().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let connection = rt.block_on(cluster.connect("postgres")).unwrap();
        rt.block_on(async {
            connection.batch_execute(GRANTS).await.unwrap();
            connection.execute(TASKS, &[&publications]).await.unwrap();
            connection.batch_execute(WORKFLOWS).await.unwrap();
            connection.batch_execute(initial).await.unwrap();
        });
        let pg = PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("fixture")
        };
        Some(Self {
            store: PgExternalDeliveryStoreFactory::new(pg, "fixture").unwrap(),
            rt,
            cluster,
        })
    }
    /// Initial enrollment is intentionally insufficient. Seed a protected passing receipt
    /// and submit its candidate through the same scoped observer as the installed worker.
    pub(crate) fn qualify_initial_head(&self) {
        use forge_work::publication::delivery_stores::{
            DeliveryStorePort, ObservedReleaseCandidate,
        };
        self.seed("INSERT INTO forge_agent.delivery_projects(owner_id,project_alias,repository)
            VALUES('fixture','homelab','fixture/homelab');
            INSERT INTO forge_agent.delivery_capability_grants VALUES('forge_coding_reconciler','fixture','homelab','observe',true);
            INSERT INTO forge_agent.post_merge_verification_grants VALUES('forge_coding_reconciler','fixture','homelab',true)");
        let mut store = self.store.create();
        assert!(store.claim("before-first-observation").unwrap().is_none());
        let db = forge_postgres::delivery_workers_adapter::PgDeliveryWorkers::new(PgConfig {
            host: self.cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("fixture")
        });
        let head = "b".repeat(40);
        let tree = "d".repeat(40);
        let observed = db
            .delivery_observe("homelab", "fixture/homelab", &head, &tree, None)
            .unwrap();
        assert!(store.claim("first-baseline-pending").unwrap().is_none());
        self.seed("UPDATE forge_agent.delivery_ledger SET verification_status='passed',verification_receipt=
            jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,'candidate_commit',commit_sha,'candidate_tree',tree_sha)");
        assert!(store
            .claim("first-baseline-without-candidate")
            .unwrap()
            .is_none());
        assert!(db
            .record_release_candidate(ObservedReleaseCandidate {
                verification: uuid::Uuid::parse_str(observed["verification_id"].as_str().unwrap())
                    .unwrap(),
                project: "homelab",
                repository: "fixture/homelab",
                commit: &head,
                tree: &tree,
                release_baseline: None
            })
            .unwrap());
    }

    pub(crate) fn seed(&self, sql: &str) {
        let connection = self.rt.block_on(self.cluster.connect("postgres")).unwrap();
        self.rt.block_on(connection.batch_execute(sql)).unwrap();
    }
}
