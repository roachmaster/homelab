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
    use forge_scene::bdd::{check_voice, parse, Feature, FEATURE_SCHEMA};
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::{Path, PathBuf},
    };

    let schema: serde_json::Value = serde_json::from_str(FEATURE_SCHEMA).unwrap();
    let rust_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("Forge Scene workspace root");
    let mut paths = Vec::new();
    let mut owners = Vec::new();
    #[derive(serde::Deserialize)]
    struct Index {
        workspaces: Vec<String>,
    }
    let index: Index = serde_yaml_ng::from_str(include_str!("../../../workspaces.yaml")).unwrap();
    for set in index.workspaces {
        owners.extend(
            fs::read_dir(rust_root.join(set))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.join("Cargo.toml").is_file()),
        );
    }
    owners.push(rust_root.join("runtime/forge-work/worker"));
    for owner in owners {
        let features = owner.join("features");
        if features.is_dir() {
            paths.extend(
                fs::read_dir(features)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|extension| extension == "feature")
                    }),
            );
        }
    }
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with(env!("CARGO_MANIFEST_DIR"))),
        "the schema test must discover Forge Scene's own feature files"
    );
    paths.sort();
    assert!(!paths.is_empty(), "workspace feature files must exist");

    let mut failures = Vec::new();
    let mut features: BTreeMap<PathBuf, Feature> = BTreeMap::new();
    for path in paths {
        let source = fs::read_to_string(&path).unwrap();
        let relative = path.strip_prefix(rust_root).unwrap();
        let feature = match parse(&source) {
            Ok(feature) => feature,
            Err(error) => {
                failures.push(format!("{}: {error}", relative.display()));
                continue;
            }
        };
        if let Err(error) = forge_scene::json_schema::validate(&schema, &feature.to_json()) {
            failures.push(format!("{}: {error}", relative.display()));
        }
        for error in check_voice(&feature) {
            failures.push(format!("{}: {error}", relative.display()));
        }
        features.insert(relative.to_owned(), feature);
    }
    assert!(
        failures.is_empty(),
        "workspace feature validation failed:\n{}",
        failures.join("\n")
    );

    for name in ["workspace_sync.feature", "task_dispatch_claim.feature"] {
        let titles = |owner: &str| {
            features[&Path::new(owner).join("features").join(name)]
                .scenarios
                .iter()
                .map(|case| &case.title)
                .collect::<Vec<_>>()
        };
        let postgres = titles("runtime/forge-postgres");
        assert_eq!(
            postgres,
            titles("runtime/forge-work"),
            "broker saga must align for {name}"
        );
        assert_eq!(
            postgres,
            titles("runtime/forge-work/worker"),
            "proxy saga must align for {name}"
        );
    }

    let mut edges = BTreeSet::new();
    for (path, feature) in &features {
        let name = path.file_name().unwrap().to_string_lossy();
        if !name.starts_with("forge_edge_") {
            continue;
        }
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
