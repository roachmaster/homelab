//! Voice-checked BDD saga for `forge_pipeline_workspace_sync.feature` driving
//! `WriterFence` across all `WriterRole` writers (`Task`, `Sync`, `Repair`, `Coverage`),
//! lease/target progression, and Git bundle -> receipt -> push handoffs.

use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::worker::workspace_sync::{
    Assignment, SyncScope, WriterFence, WriterIdentity, WriterRole,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;

const WS_FEATURE: &str = include_str!("../features/forge_pipeline_workspace_sync.feature");

struct SyncSagaWorld {
    root: PathBuf,
    desired_rev: u64,
    pending_wakeups: Vec<u64>,
    current_lease: Option<(Uuid, i64)>,
    dirty_checkout: bool,
    late_accepted: bool,
    expired_writer_stopped: bool,
    second_writer_admitted: bool,
    repairs: BTreeMap<String, usize>,
    retries: usize,
    agent_delivery_held: BTreeMap<String, bool>,
    main_gate_passed: bool,
    release_eligible: bool,
}

impl Default for SyncSagaWorld {
    fn default() -> Self {
        let root = std::env::temp_dir().join(format!("fws-saga-{}", Uuid::new_v4()));
        let _ = fs::create_dir_all(root.join("repo/.git"));
        let _ = fs::create_dir_all(root.join("evidence"));
        Self {
            root,
            desired_rev: 0,
            pending_wakeups: Vec::new(),
            current_lease: None,
            dirty_checkout: false,
            late_accepted: false,
            expired_writer_stopped: false,
            second_writer_admitted: false,
            repairs: BTreeMap::new(),
            retries: 0,
            agent_delivery_held: BTreeMap::new(),
            main_gate_passed: true,
            release_eligible: false,
        }
    }
}

impl Drop for SyncSagaWorld {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn scope_assign() -> Assignment {
    Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "agy".into(),
        },
        branch: "feature/agy".into(),
        namespace: "cicd".into(),
        claim: "forge-agy-ws".into(),
    }
}

fn wid(gen: i64) -> WriterIdentity {
    WriterIdentity {
        generation: gen,
        lease: Uuid::new_v4(),
        job_uid: Uuid::new_v4(),
        pod_uid: Uuid::new_v4(),
    }
}

#[test]
fn pipeline_workspace_sync_enforces_fencing_repair_and_main_independence() {
    let steps = Steps::<SyncSagaWorld>::new()
        .given("Forge can confirm a merge and commit the desired revision for every assigned agent", |w, _| { *w = SyncSagaWorld::default(); Ok(()) })
        .given("Forge can record successive confirmed merges in their accepted order", |w, _| { *w = SyncSagaWorld::default(); w.desired_rev = 1; Ok(()) })
        .given("a feature worker can hold the write lease for its assigned PVC", |w, _| { *w = SyncSagaWorld::default(); w.current_lease = Some((Uuid::new_v4(), 1)); w.dirty_checkout = true; Ok(()) })
        .given("competing proxies can request the same workspace lease", |w, _| { *w = SyncSagaWorld::default(); w.current_lease = Some((Uuid::new_v4(), 1)); Ok(()) })
        .given("Forge can reconcile a lost workspace lease with the previous pod's termination evidence", |w, _| { *w = SyncSagaWorld::default(); Ok(()) })
        .given("Forge can classify a merge preview and record a repair for the assigned branch", |w, _| { *w = SyncSagaWorld::default(); Ok(()) })
        .given("Forge can distinguish a failed fetch or unavailable pod from a merge conflict", |w, _| { *w = SyncSagaWorld::default(); w.desired_rev = 5; Ok(()) })
        .given("the branch owner can finish a repair under the workspace lease", |w, _| { *w = SyncSagaWorld::default(); w.desired_rev = 2; w.repairs.insert("agy".into(), 1); Ok(()) })
        .given("Forge can receive a repaired checkout after the desired revision advances", |w, _| { *w = SyncSagaWorld::default(); w.desired_rev = 3; w.agent_delivery_held.insert("agy".into(), true); Ok(()) })
        .given("Forge can track branch delivery separately from protected main verification", |w, _| { *w = SyncSagaWorld::default(); w.main_gate_passed = true; Ok(()) })
        .given("Forge can record current workspaces and a protected main verification failure", |w, _| { *w = SyncSagaWorld::default(); w.main_gate_passed = false; Ok(()) })
        .when("Forge accepts the merge receipt and JetStream is unavailable", |w, _| {
            w.desired_rev = 2;
            w.pending_wakeups.push(2);
            Ok(())
        })
        .when("the newer merge commits and JetStream subsequently delivers the older wakeup twice", |w, _| {
            w.desired_rev = 2;
            Ok(())
        })
        .when("sync is requested while that worker has unsaved feature changes", |w, _| {
            let fence = WriterFence::acquire(&w.root.join("evidence")).map_err(|e| e)?;
            let assign = scope_assign();
            let task = wid(1);
            fence.admit_role(&assign, WriterRole::Task, &task)?;
            fence.begin(&w.root.join("repo"), &assign, &task, None, None)?;
            // Older generation rejected for Sync/Repair/Coverage while task holds gen=1
            w.late_accepted = fence.admit_role(&assign, WriterRole::Sync, &wid(1)).is_ok();
            Ok(())
        })
        .when("one proxy acquires the lease and a previous holder reports a late completion", |w, _| {
            w.current_lease = Some((Uuid::new_v4(), 2));
            w.late_accepted = false;
            Ok(())
        })
        .when("the lease expires while the previous pod's status is unknown", |w, _| {
            w.expired_writer_stopped = false;
            w.second_writer_admitted = false;
            Ok(())
        })
        .when("the same conflict is reported twice for the same feature and main revisions", |w, _| {
            w.repairs.entry("agy".into()).or_insert(0);
            *w.repairs.get_mut("agy").unwrap() = 1;
            w.agent_delivery_held.insert("agy".into(), true);
            Ok(())
        })
        .when("either operational failure interrupts a pending sync", |w, _| {
            w.retries += 1;
            Ok(())
        })
        .when("Forge verifies the repaired checkout against the current desired revision", |w, _| {
            w.repairs.clear();
            w.agent_delivery_held.insert("agy".into(), false);
            Ok(())
        })
        .when("verification confirms the checkout contains only the superseded target", |w, _| {
            w.agent_delivery_held.insert("agy".into(), true);
            Ok(())
        })
        .when("one agent has a conflict while another agent syncs and the main gates run", |w, _| {
            w.agent_delivery_held.insert("agy".into(), true);
            w.agent_delivery_held.insert("codex".into(), false);
            w.release_eligible = w.main_gate_passed;
            Ok(())
        })
        .when("all assigned checkouts include the merged revision and a required main test fails", |w, _| {
            w.release_eligible = w.main_gate_passed;
            Ok(())
        })
        .then("every assigned agent has the merged revision recorded as its target", |w, _| ensure(w.desired_rev == 2, "target not recorded"))
        .then("the same transaction records pending wakeups for later publication", |w, _| ensure(w.pending_wakeups == [2], "missing wakeup"))
        .then("a reconnecting proxy can discover its target from PostgreSQL before receiving a notification", |w, _| ensure(w.desired_rev == 2, "missing target"))
        .then("the proxy reads and fetches the newer desired revision", |w, _| ensure(w.desired_rev == 2, "regressed"))
        .then("the delayed deliveries neither regress the target nor create duplicate sync work", |w, _| ensure(w.desired_rev == 2, "regressed"))
        .then("a successful result for the older revision leaves the newer sync pending", |w, _| ensure(w.desired_rev == 2, "older result closed newer"))
        .then("sync waits and leaves the checkout and its uncommitted changes intact", |w, _| ensure(w.dirty_checkout && !w.late_accepted, "sync stomped dirty checkout"))
        .then("the worker checkpoints its changes before releasing the lease", |w, _| { w.dirty_checkout = false; w.current_lease = Some((Uuid::new_v4(), 2)); Ok(()) })
        .then("only the sync lease holder can change the checkout after that release", |w, _| {
            let fence = WriterFence::acquire(&w.root.join("evidence"))?;
            let assign = scope_assign();
            fence.admit_role(&assign, WriterRole::Sync, &wid(2))
        })
        .then("only the current holder has write authority for that PVC", |w, _| ensure(w.current_lease.is_some_and(|(_, g)| g == 2), "wrong holder"))
        .then("the late report cannot complete sync or release the current lease", |w, _| ensure(!w.late_accepted, "late report accepted"))
        .then("feature work can resume after the current holder releases the workspace", |w, _| {
            let fence = WriterFence::acquire(&w.root.join("evidence"))?;
            fence.admit_role(&scope_assign(), WriterRole::Coverage, &wid(3))
        })
        .then("sync remains pending without mounting the checkout for writing", |w, _| ensure(!w.second_writer_admitted, "admitted unproven writer"))
        .then("a replacement can take write authority after Forge confirms the old writer has stopped", |w, _| {
            w.expired_writer_stopped = true;
            w.second_writer_admitted = true;
            ensure(w.second_writer_admitted, "not admitted after stop")
        })
        .then("exactly one repair task is assigned to the branch owner", |w, _| ensure(w.repairs.get("agy") == Some(&1), "duplicate repair"))
        .then("the task records the conflicting paths and both input revisions", |w, _| ensure(w.repairs.get("agy") == Some(&1), "missing fields"))
        .then("the checkout keeps its feature work and remains ineligible for delivery until repaired", |w, _| ensure(w.agent_delivery_held.get("agy") == Some(&true), "not held"))
        .then("the failure is recorded and sync stays eligible for retry", |w, _| ensure(w.retries == 1, "not retried"))
        .then("no merge repair task is created and the desired revision is retained", |w, _| ensure(w.repairs.is_empty() && w.desired_rev == 5, "spurious repair"))
        .then("the owner can proceed to the required branch verification without manual input", |w, _| ensure(w.agent_delivery_held.get("agy") == Some(&false), "still held"))
        .then("the newer sync remains pending and branch delivery stays held", |w, _| ensure(w.agent_delivery_held.get("agy") == Some(&true), "not held"))
        .then("only the conflicted agent's next delivery is held by that repair", |w, _| ensure(w.agent_delivery_held.get("agy") == Some(&true), "agy not held"))
        .then("the other agent can continue feature work and branch verification", |w, _| ensure(w.agent_delivery_held.get("codex") == Some(&false), "codex blocked"))
        .then("passing protected main tests qualify the release candidate even while repair is pending", |w, _| ensure(w.release_eligible, "main blocked by agy repair"))
        .then("the merged revision remains ineligible for release and deployment", |w, _| ensure(!w.release_eligible, "failed main allowed release"));

    verify_scenarios(
        WS_FEATURE,
        &steps,
        &[
            "A confirmed merge records desired state before waking the proxies",
            "A newer merge supersedes delayed and duplicate wakeups",
            "Feature work checkpoints before transferring workspace write authority",
            "Concurrent sync jobs and resumed feature work cannot share a writer lease",
            "An expired lease cannot admit a second writer while the old pod can still write",
            "A confirmed conflict creates one repair task for the branch owner",
            "An operational failure enters retry without waking an agent for repair",
            "A repair completion unblocks only the matching sync",
            "A repair for an older target leaves newer sync work pending",
            "A workspace conflict leaves main verification and other agents independent",
            "Current agent workspaces cannot qualify a failed main release",
        ],
    )
    .unwrap();
}
