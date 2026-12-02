use super::*;
use forge_work_publication::jenkins_observer::JenkinsObserverError;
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
        let mut port = SharedJenkinsObserver(shared.clone());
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
