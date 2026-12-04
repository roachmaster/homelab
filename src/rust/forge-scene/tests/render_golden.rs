//! Schema + template + data must reproduce the checked-in code exactly, and
//! the generated code must follow the construction rules.

use forge_scene::render::{load, render, RenderError};

const DOG_YAML: &str = include_str!("../scenes/dog.yaml");
const DOG_RS: &str = include_str!("../generated/dog.rs");

#[test]
fn dog_scene_renders_byte_for_byte() {
    let rendered = render(DOG_YAML).expect("dog scene renders");
    if rendered != DOG_RS {
        let line = rendered
            .lines()
            .zip(DOG_RS.lines())
            .position(|(a, b)| a != b)
            .map_or_else(|| "length".to_string(), |i| format!("line {}", i + 1));
        panic!(
            "generated/dog.rs is stale (first difference at {line}); run \
             `cargo run -p forge-scene -- render scenes/dog.yaml generated/dog.rs`"
        );
    }
}

#[test]
fn rendering_is_deterministic() {
    assert_eq!(render(DOG_YAML).unwrap(), render(DOG_YAML).unwrap());
}

/// Impl and decorator types may only be built inside a factory or decorator
/// impl. Providers, slots and the container are not instances of a port.
#[test]
fn instances_are_only_constructed_inside_factories() {
    let scene = load(DOG_YAML).unwrap();
    let mut guarded: Vec<String> = scene
        .instances
        .iter()
        .map(|i| forge_scene::scene::pascal(&i.name))
        .collect();
    guarded.extend(
        scene
            .decorators
            .iter()
            .map(|d| forge_scene::scene::pascal(&d.name)),
    );
    let mut inside_factory = false;
    for (index, line) in DOG_RS.lines().enumerate() {
        if line.starts_with("impl ") {
            inside_factory = line.contains("Factory<") || line.contains("Decorator<");
        }
        if line == "}" {
            inside_factory = false;
        }
        for ty in &guarded {
            for construction in [format!("Arc::new({ty})"), format!("Arc::new({ty} {{")] {
                if line.contains(&construction) && !inside_factory {
                    panic!("line {}: {ty} is constructed outside a factory", index + 1);
                }
            }
            let literal = format!(" {ty} {{");
            if line.contains(&literal)
                && !line.contains("struct")
                && !line.contains("impl")
                && !inside_factory
            {
                panic!("line {}: {ty} is constructed outside a factory", index + 1);
            }
        }
    }
}

#[test]
fn business_code_has_no_option_or_string_lookup() {
    let business = DOG_RS
        .split("// ---- Container")
        .next()
        .expect("generated file has a container section");
    assert!(
        !business.contains("Option<"),
        "ports and impls must not expose Option"
    );
    assert!(!business.contains("HashMap") && !business.contains("Any"));
}

fn rejects(yaml: &str) -> String {
    match load(yaml) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("scene should be rejected"),
    }
}

#[test]
fn the_schema_rejects_unknown_fields_and_bad_names() {
    let unknown = DOG_YAML.replace("title: A dog", "colour: brown\ntitle: A dog");
    assert!(
        matches!(load(&unknown), Err(RenderError::Schema(_))),
        "{}",
        rejects(&unknown)
    );
    let lifecycle = DOG_YAML.replace("lifecycle: transient", "lifecycle: pooled");
    assert!(matches!(load(&lifecycle), Err(RenderError::Schema(_))));
    let name = DOG_YAML.replace("name: Kennel", "name: kennel");
    assert!(matches!(load(&name), Err(RenderError::Schema(_))));
}

#[test]
fn semantic_rules_catch_wiring_the_template_cannot_compile() {
    let unknown_port = DOG_YAML.replace("port: Kennel\n", "port: Cattery\n");
    assert!(rejects(&unknown_port).contains("unknown port"));
    let double_bind = DOG_YAML.replace("bind: [rex]", "bind: [rex, pretend_dog]");
    assert!(rejects(&double_bind).contains("twice"));
    let optional_without_default = DOG_YAML.replace("    default: untrained\n", "");
    assert!(rejects(&optional_without_default).contains("needs a port default"));
    let unanswered = DOG_YAML.replace(
        "      - { verb: settle, ask: [training.settle], otherwise: whines }\n",
        "",
    );
    assert!(rejects(&unanswered).contains("every verb"));
    let bound_assisted = DOG_YAML.replace("bind: [rex]", "bind: [rex, engraved_collar]");
    assert!(rejects(&bound_assisted).contains("assisted"));
}

#[test]
fn feature_files_parse_into_the_feature_schema() {
    use forge_scene::bdd::{check_voice, parse, FEATURE_SCHEMA};
    use std::{collections::BTreeSet, fs, path::Path};

    let schema: serde_json::Value = serde_json::from_str(FEATURE_SCHEMA).unwrap();
    let validate = |source: &str| {
        let feature = parse(source).unwrap();
        forge_scene::json_schema::validate(&schema, &feature.to_json()).unwrap();
        let violations = check_voice(&feature);
        assert!(violations.is_empty(), "{}: {violations:?}", feature.title);
        feature
    };

    for source in [
        include_str!("../features/dog.feature"),
        include_str!("../features/forge_core_providers.feature"),
        include_str!("../features/forge_jobs.feature"),
        include_str!("../features/forge_template_renderers.feature"),
        include_str!("../features/forge_jetstream_k3s.feature"),
        include_str!("../features/forge_pipeline_agent_proxy.feature"),
        include_str!("../features/forge_pipeline_workspace_sync.feature"),
        include_str!("../features/forge_pipeline_artifact_distribution.feature"),
        include_str!("../features/forge_pipeline_release_branch.feature"),
        include_str!("../features/forge_pipeline_branch_verification.feature"),
        include_str!("../features/forge_pipeline_dead_letter.feature"),
        include_str!("../features/forge_pipeline_k3s_promotion.feature"),
        include_str!("../features/forge_pipeline_main_recovery.feature"),
        include_str!("../features/forge_pipeline_main_verification.feature"),
        include_str!("../features/forge_pipeline_plan_review.feature"),
        include_str!("../features/saga_revise_resume_deadend.feature"),
        include_str!("../features/saga_release_cascade.feature"),
    ] {
        validate(source);
    }

    let assert_matching_sagas = |postgres, broker, proxy, expected_count| {
        let titles = |source| {
            validate(source)
                .scenarios
                .into_iter()
                .map(|case| case.title)
                .collect::<Vec<_>>()
        };
        let postgres_titles = titles(postgres);
        assert_eq!(postgres_titles.len(), expected_count);
        assert_eq!(
            postgres_titles,
            titles(broker),
            "broker saga must stay aligned"
        );
        assert_eq!(
            postgres_titles,
            titles(proxy),
            "proxy saga must stay aligned"
        );
    };
    assert_matching_sagas(
        include_str!("../../forge-postgres/features/workspace_sync.feature"),
        include_str!("../../forge-work/features/workspace_sync.feature"),
        include_str!("../../forge-work-worker/features/workspace_sync.feature"),
        11,
    );
    assert_matching_sagas(
        include_str!("../../forge-postgres/features/task_dispatch_claim.feature"),
        include_str!("../../forge-work/features/task_dispatch_claim.feature"),
        include_str!("../../forge-work-worker/features/task_dispatch_claim.feature"),
        3,
    );

    let features_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("features");
    let mut edges = BTreeSet::new();
    for entry in fs::read_dir(features_dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("forge_edge_") || !name.ends_with(".feature") {
            continue;
        }
        let feature = validate(&fs::read_to_string(entry.path()).unwrap());
        let [source, destination, direction, ..] = feature.narrative.as_slice() else {
            panic!("{name} must declare its source, destination, and direction");
        };
        let source = source
            .strip_prefix("Source = ")
            .filter(|value| !value.is_empty());
        let destination = destination
            .strip_prefix("Destination = ")
            .filter(|value| !value.is_empty());
        let (Some(source), Some(destination)) = (source, destination) else {
            panic!("{name} must name both ends");
        };
        assert!(
            matches!(
                direction.as_str(),
                "Direction = Unidirectional" | "Direction = Bidirectional"
            ),
            "{name} must declare a valid direction"
        );
        assert!(
            edges.insert((source.to_owned(), destination.to_owned())),
            "duplicate edge in {name}"
        );
    }
    assert!(!edges.is_empty(), "component edge features must exist");
}
