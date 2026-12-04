use super::*;

fn defaults() -> Yaml {
    yaml(
        b"auth: {database: postgres, password: '', existingSecret: ''}\n\
          persistence: {enabled: false, storageClass: '', size: 1Gi}\n\
          service: {type: ClusterIP}",
        "upstream fixture",
    )
    .unwrap()
}

#[test]
fn archive_name_accepts_only_a_bounded_stable_version() {
    assert_eq!(archive_name("0.22.1").unwrap(), "postgres-0.22.1.tgz");
    for version in [
        "0.22",
        "0.22.1.0",
        "0..1",
        "0.22.1-rc.1",
        "0.22.1+build",
        "../0.22.1",
        "０.22.1",
        &format!("0.22.{}", "1".repeat(60)),
    ] {
        assert!(
            matches!(archive_name(version), Err(K8sError::Validation(_))),
            "{version:?}"
        );
    }
}

#[test]
fn data_rejects_unsupported_keys_types_and_public_service_overrides() {
    let defaults = defaults();
    validate_data(DEFAULT_DATA.as_bytes(), &defaults).unwrap();
    for (data, message) in [
        (
            format!("{DEFAULT_DATA}extra: true\n"),
            "unexpected sections",
        ),
        (
            DEFAULT_DATA.replace("database: homelab", "database: homelab\n  password: sample"),
            "unexpected overrides in auth",
        ),
        (
            DEFAULT_DATA.replace("database: homelab", "database: false"),
            "unsupported PostgreSQL chart value auth.database",
        ),
        (
            DEFAULT_DATA.replace("enabled: true", "enabled: false"),
            "requires persistence and a ClusterIP service",
        ),
        (
            DEFAULT_DATA.replace("type: ClusterIP", "type: NodePort"),
            "requires persistence and a ClusterIP service",
        ),
    ] {
        assert!(
            matches!(validate_data(data.as_bytes(), &defaults), Err(K8sError::Validation(error)) if error.contains(message)),
            "{data}"
        );
    }
    assert!(matches!(
        validate_data(b"auth: [", &defaults),
        Err(K8sError::Parse(error)) if error.starts_with("data.yaml:")
    ));
}

#[test]
fn chart_defaults_must_support_the_overrides_and_generate_credentials() {
    for credential in ["password", "existingSecret"] {
        let mut upstream = defaults();
        upstream["auth"][credential] = Yaml::String("preset".into());
        assert!(matches!(
            validate_data(DEFAULT_DATA.as_bytes(), &upstream),
            Err(K8sError::Validation(error)) if error.contains("generate its own")
        ));
    }

    let mut upstream = defaults();
    upstream["persistence"]["storageClass"] = Yaml::Null;
    assert!(matches!(
        validate_data(DEFAULT_DATA.as_bytes(), &upstream),
        Err(K8sError::Validation(error)) if error.ends_with("persistence.storageClass")
    ));
}

#[test]
fn a_render_requires_a_stateful_set_and_usable_yaml() {
    assert!(matches!(
        public_manifest("kind: Service\nmetadata: {name: postgres}"),
        Err(K8sError::Validation(error)) if error.contains("StatefulSet")
    ));
    for rendered in ["# no resources", "kind: ["] {
        assert!(matches!(public_manifest(rendered), Err(K8sError::Parse(_))));
    }
}
