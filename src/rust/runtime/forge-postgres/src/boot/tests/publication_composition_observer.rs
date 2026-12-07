//! Publication observer wiring and shared access behavior.

use super::*;
use forge_work::publication::jenkins_observer::JenkinsObserverError;
use forge_work::worker::config_profile::{AccountConfig, DatabaseConfig};

struct Observer(Arc<Mutex<Vec<String>>>);
impl JenkinsObserverPort for Observer {
    fn find(
        &mut self,
        job: &str,
        expected: &Value,
    ) -> Result<Option<(String, Value)>, JenkinsObserverError> {
        self.0
            .lock()
            .unwrap()
            .push(format!("{job}:{}", expected["action_id"].as_str().unwrap()));
        Ok(None)
    }
    fn assert_scope(
        &mut self,
        job: &str,
        endpoint: &str,
        parameters: &[String],
    ) -> Result<(), JenkinsObserverError> {
        assert_eq!(endpoint, "https://ci.invalid");
        assert_eq!(parameters, ["ACTION_ID"]);
        self.0.lock().unwrap().push(format!("scope:{job}"));
        Ok(())
    }
}
#[test]
fn selected_observer_is_preserved_for_each_delivery_consumer() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let shared: Arc<Mutex<Box<dyn JenkinsObserverPort>>> =
        Arc::new(Mutex::new(Box::new(Observer(calls.clone()))));
    for consumer in ["native", "main", "source"] {
        let mut port = SharedCiObserver(shared.clone());
        port.assert_scope(consumer, "https://ci.invalid", &["ACTION_ID".into()])
            .unwrap();
        assert!(port
            .find(consumer, &json!({"action_id":consumer}))
            .unwrap()
            .is_none());
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "scope:native",
            "native:native",
            "scope:main",
            "main:main",
            "scope:source",
            "source:source"
        ]
    );
}

#[test]
fn git_bytes_timeout_with_pins_studio_git_policy_and_clamped_timeout() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
    double.push_exit(0, b"tree-sha\n", b"");
    double.push_timeout(Duration::from_millis(100), true);

    let ok =
        git_bytes_timeout_with(&double, Path::new("/repo"), &["rev-parse", "HEAD"], 12.5).unwrap();
    assert_eq!(ok, b"tree-sha\n");

    let timed = git_bytes_timeout_with(&double, Path::new("/repo"), &["status"], 0.0).unwrap_err();
    assert_eq!(timed, "git timed out");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        recorded[0].timeout,
        forge_clients::process::TimeoutPolicy::Bounded(Duration::from_secs_f64(12.5))
    );
    assert_eq!(
        recorded[1].timeout,
        forge_clients::process::TimeoutPolicy::Bounded(Duration::from_millis(100))
    );
}

#[test]
fn publication_assembly_rejects_invalid_delivery_selection_before_startup() {
    let state_root = std::env::temp_dir().join(format!(
        "forge-publication-selection-{}",
        std::process::id()
    ));
    let worker = WorkerConfig {
        worker_id: "verification-worker".into(),
        owner: "verification-owner".into(),
        database: DatabaseConfig {
            host: state_root.join("unavailable-socket"),
            port: 5432,
            name: "forge".into(),
            user: "forge".into(),
            reconciler_user: "forge_coding_reconciler".into(),
            passfile: None,
        },
        account: AccountConfig {
            user: "forge".into(),
            uid: 1000,
            gid: 1000,
            home: state_root.join("home"),
        },
        workspace_root: state_root.join("workspaces"),
        state_root: state_root.clone(),
        projects: vec![("homelab".into(), state_root.join("repo"))],
        autonomous_projects: vec!["homelab".into()],
        profiles: Vec::new(),
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".into(),
        resource_profile: "forge-native".into(),
        build_results_root: None,
        source_path: None,
    };
    let raw = json!({
        "worker_config": state_root.join("worker.json"),
        "repositories": {"homelab": "example/homelab"},
        "github_config_dir": worker.account.home.join(".config/gh"),
    });
    let mut config =
        forge_work::publication::publication_config::parse_config(&raw, &worker, None).unwrap();
    let rejected = |config: &PublicationConfig, observer, expected: &str| {
        let error = create_publication_worker(config, Arc::new(AtomicBool::new(false)), observer)
            .err()
            .expect("configuration rejected before startup");
        assert_eq!(error, expected);
        assert!(!state_root.exists());
    };

    assert!(validate_factory_selection(&config, false).is_ok());
    rejected(
        &config,
        Some(Box::new(Observer(Arc::new(Mutex::new(Vec::new()))))),
        "A Jenkins observer requires a selected Jenkins delivery consumer",
    );
    config.merge_method = "squash".into();
    rejected(
        &config,
        None,
        "Trusted merge requires explicit verified project source selection",
    );

    config.merge_method = "merge".into();
    config.post_merge_enabled = true;
    rejected(
        &config,
        None,
        "Post-merge verification requires explicit trusted Jenkins selection",
    );

    config.merge_enabled = true;
    config.hosted_provider = "jenkins".into();
    config.post_merge_jenkins_delivery_config = Some(state_root.join("jenkins.json"));
    config.source_observation_enabled = true;
    rejected(
        &config,
        None,
        "Delivery capabilities require the unified scoped Jenkins consumer",
    );
    config.delivery_enabled = true;
    config.jenkins_verification_profile = "forge-sdlc-jenkins-v4".into();
    config.release_enabled = true;
    config.release_actor_sha256 = Some("A".repeat(64));
    rejected(
        &config,
        None,
        "Invalid frozen delivery capability configuration",
    );

    config.release_actor_sha256 = Some("a".repeat(64));
    assert!(validate_factory_selection(&config, true).is_ok());
    assert!(!state_root.exists());
}
