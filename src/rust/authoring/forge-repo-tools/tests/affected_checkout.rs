//! Exercise the installed repository binary against the checkout outside its build tree.
#[path = "../../../tests/support/affected_checkout.rs"]
mod fixture;
use fixture::{checkout, Workspace};
use serde_json::Value;
use std::fs;
fn plan(w: &Workspace) -> Value {
    w.run(
        env!("CARGO_BIN_EXE_forge-repo"),
        &["affected", "build", "--main"],
        &w.root.join("src/rust"),
    );
    serde_yaml_ng::from_slice(&fs::read(w.root.join("output/plan.yaml")).unwrap()).unwrap()
}

#[test]
fn external_compiler_inputs_rebuild_and_independent_documentation_skips_compilation() {
    let w = Workspace::default();
    checkout(&w);
    let root_lib = w.root.join("output/debug/libforge_core.rlib");
    let original = fs::metadata(&root_lib).unwrap().modified().unwrap();
    w.write("docs/compiled.md", "replacement");
    w.commit();
    let report = plan(&w);
    assert_eq!(
        report["selected_rust_crates"],
        serde_json::json!(["application", "leaf", "middle"])
    );
    assert_eq!(
        report["embedded_inputs"]["docs/compiled.md"],
        serde_json::json!(["crate:leaf"])
    );
    assert_eq!(
        report["direct_dependents"],
        serde_json::json!(["crate:middle"])
    );
    assert_eq!(
        report["transitive_dependents"],
        serde_json::json!(["crate:application"])
    );
    assert_eq!(
        w.run(
            w.root.join("output/debug/application").to_str().unwrap(),
            &[],
            &w.root
        ),
        b"replacement"
    );
    assert_eq!(
        fs::metadata(&root_lib).unwrap().modified().unwrap(),
        original
    );

    w.write("docs/independent.md", "a note");
    w.commit();
    let report = plan(&w);
    assert_eq!(report["selected_rust_crates"], serde_json::json!([]));
    assert_eq!(report["commands"], serde_json::json!([]));
}
