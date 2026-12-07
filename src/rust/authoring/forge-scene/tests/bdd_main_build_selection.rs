//! Execute affected main selection through the registered repository application with real Cargo and Git.
#[path = "../../../tests/support/affected_checkout.rs"]
mod fixture;
use fixture::{checkout, Workspace};
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::InstanceProvider};
use forge_repo_tools::{
    register_repo_tools_with, AffectedOptions, RepoProcRequest, RepoProcResponse, RepoToolError,
    RepoToolsConfig, SystemRepoFs, SystemRepoProcess,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, time::SystemTime};

/// Redirect the real Cargo subprocesses to the owned scenario cache.
#[derive(Clone)]
struct Cache(PathBuf);
impl IoClient for Cache {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;
    fn execute(&self, mut r: RepoProcRequest) -> Result<RepoProcResponse, RepoToolError> {
        r.env_overrides
            .insert("CARGO_TARGET_DIR".into(), self.0.to_str().unwrap().into());
        r.env_overrides
            .insert("CARGO_ENCODED_RUSTFLAGS".into(), String::new());
        SystemRepoProcess.execute(r)
    }
}
fn registered_plan(w: &Workspace) -> Result<Value, String> {
    let cache = w.root.join("output");
    let config = RepoToolsConfig::for_repo_root(&w.root);
    let group = register_repo_tools_with(config, SystemRepoFs, Cache(cache.clone()))
        .map_err(|e| e.to_string())?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let service = factories
        .service
        .into_singleton()
        .map_err(|e| e.to_string())?;
    let plan = cache.join("plan.yaml");
    let options = AffectedOptions {
        scope: "main".into(),
        base_ref: "HEAD^1..HEAD".into(),
        ast_out: Some(cache.join("graph.yaml")),
        plan_out: Some(plan.clone()),
        ..AffectedOptions::default()
    };
    let outcome = service
        .acquire()
        .map_err(|e| e.to_string())?
        .run_affected(&options)
        .map_err(|e| e.to_string())?;
    ensure(
        outcome.exit_code == 0,
        format!("affected build failed: {:?}", outcome.stderr_lines),
    )?;
    serde_yaml_ng::from_slice(&fs::read(plan).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}
#[derive(Default)]
struct Build {
    workspace: Workspace,
    plan: Value,
    upstream: Option<SystemTime>,
}

impl Build {
    fn setup(&mut self) -> Result<(), String> {
        checkout(&self.workspace);
        self.upstream = Some(self.upstream_time()?);
        Ok(())
    }
    fn upstream_time(&self) -> Result<SystemTime, String> {
        fs::metadata(self.workspace.root.join("output/debug/libforge_core.rlib"))
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())
    }
    fn change(&mut self, path: &str, content: &str) -> Result<(), String> {
        self.workspace.write(path, content);
        self.workspace.commit();
        self.plan = registered_plan(&self.workspace)?;
        Ok(())
    }
}

#[test]
fn main_build_selection_executes_the_first_parent_delta_in_the_candidate_checkout() {
    let steps=Steps::<Build>::new()
        .given("Forge can compare the merged source with main immediately before the merge and resolve the workspace dependency graph", |w,_|w.setup())
        .when("the merge changes a non-root crate with both direct and indirect dependents",|w,_|
            w.change("src/rust/leaf/src/lib.rs",r#"pub const VALUE:&str="changed leaf";"#))
        .then("the build plan recompiles the changed crate and every transitive dependent affected by it",|w,_|{
            let output=w.workspace.run(w.workspace.root.join("output/debug/application").to_str().unwrap(),&[],&w.workspace.root);
            ensure(w.plan["selected_rust_crates"]==json!(["application","leaf","middle"]) && output==b"changed leaf",
                "application did not consume the new leaf through its middle dependency")
        })
        .then("unrelated crates stay out of the plan and compatible unchanged build outputs are reused",|w,_|
            ensure(w.plan["commands"].as_array().is_some_and(|cmds|cmds.len()==1 &&
                cmds[0]["argv"].as_array().is_some_and(|args|args.iter().all(|a|a!="unrelated" && a!="--workspace"))) &&
                Some(w.upstream_time()?)==w.upstream,"unrelated compilation or changed upstream artifact"))
        .then("the receipt records the selected crates and why each was selected",|w,_|
            ensure(w.plan["changed_modules"]==json!(["crate:leaf"]) && w.plan["direct_dependents"]==json!(["crate:middle"])
                && w.plan["transitive_dependents"]==json!(["crate:application"]),"written plan lacks the selection reasons"))
        .given("the main build policy can declare which foundational crates require a workspace rebuild",|w,_|w.setup())
        .when("the merge changes a declared root crate",|w,_|w.change("src/rust/forge-core/src/lib.rs","pub const ROOT:u64=2;"))
        .then("the build plan selects the full Rust workspace and records the root crate that triggered it",|w,_|
            ensure(w.plan["root_crate_changes"]==json!(["crate:forge-core"]) &&
                w.plan["selected_rust_crates"]==json!(["application","forge-core","leaf","middle","unrelated"]),
                "root change did not select this checkout's entire workspace"));
    let feature = include_str!("../features/forge_pipeline_main_verification.feature");
    let cases = [
        "A non-root change recompiles the affected crates and their dependents",
        "A declared root crate change recompiles the workspace",
    ];
    assert_eq!(
        verify_scenarios(feature, &steps, &cases).unwrap().scenarios,
        2
    );
}
