//! Run a genuine pending sync order against a misconfigured mounted template.
use super::*;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::worker::workspace_sync::GrantTurn;

#[derive(Default)]
struct World {
    db: Option<Arc<WorkspaceDatabase>>,
    api: Wire,
    refusals: Vec<GrantTurn>,
}

impl World {
    fn admit_sync(&mut self) -> Result<(), String> {
        let assignment = grok_assignment();
        let db = Arc::new(WorkspaceDatabase::assigned(assignment.clone()));
        db.desire(Target {
            sequence: 1,
            revision: "a".repeat(40),
        });
        let proxy = installed_workspace_proxy_with(
            assignment.clone(),
            assignment.coordinator_id()?,
            db.clone(),
        )?;
        let turn = proxy.run(()).map_err(|e| format!("{e:?}"))?;
        ensure(
            turn == Turn::Sync(SyncOutcome::Pending) && db.orders().len() == 1,
            "missing durable sync order",
        )?;
        self.db = Some(db);
        Ok(())
    }
    fn request_foreign_claim(&mut self) -> Result<(), String> {
        let db = self.db.as_ref().unwrap();
        let foreign = "forge-codex-proxy-smoke-workspace";
        for alias in [false, true] {
            let mut mounted = template();
            let volumes = mounted["grok"]["spec"]["template"]["spec"]["volumes"]
                .as_array_mut()
                .unwrap();
            if alias {
                volumes.push(json!({"name":"extra","persistentVolumeClaim":{"claimName":foreign,"readOnly":true}}));
            } else {
                volumes[0]["persistentVolumeClaim"]["claimName"] = json!(foreign);
            }
            let sessions = DatabaseSessionFactory::with_transport(
                PgConfig {
                    user: "forge_workspace_supervisor".into(),
                    ..PgConfig::new("mission-control")
                },
                Arc::new(SupervisorWire(db.clone())),
            );
            let supervisor = compose(
                sessions,
                Cluster {
                    api: self.api.clone(),
                    template: Arc::new(mounted),
                    reports: "/unused".into(),
                },
            )?;
            self.refusals.push(supervisor.run(())?);
        }
        Ok(())
    }
    fn refused(&self) -> Result<(), String> {
        let state = self.api.0.lock().unwrap();
        ensure(
            self.refusals.len() == 2
                && self.refusals.iter().all(|turn| {
                    turn.refused_agents == ["grok"] && turn.refused == 1 && turn.delivered == 0
                })
                && state.job.is_none()
                && state.pod.is_none()
                && state.writes == 0
                && state.creates == 0
                && self.db.as_ref().unwrap().orders().len() == 1,
            "a foreign claim reached a Job, Pod or writer grant",
        )
    }
}

#[test]
fn a_misassigned_workspace_is_refused_before_the_first_kubernetes_write() {
    let steps = Steps::<World>::new()
        .given(
            "Forge can scope a proxy's volume access to its agent identity",
            |w, _| w.admit_sync(),
        )
        .when("the proxy requests another agent's claim", |w, _| {
            w.request_foreign_claim()
        })
        .then(
            "the volume request is denied before that workspace is mounted",
            |w, _| w.refused(),
        );
    verify_scenarios(
        include_str!(
            "../../../../../../../authoring/forge-scene/features/forge_edge_agent_proxies_workspaces.feature"
        ),
        &steps,
        &["Workspace authority is scoped to the owning agent"],
    )
    .unwrap();
}
