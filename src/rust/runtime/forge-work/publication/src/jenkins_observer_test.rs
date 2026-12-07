use super::*;
use std::cell::RefCell;
use std::collections::HashMap as Map;

#[derive(Default)]
struct FakeClock {
    now: RefCell<f64>,
}

impl ObserverClock for FakeClock {
    fn now(&self) -> f64 {
        *self.now.borrow()
    }
}

struct FakeReader {
    files: Map<PathBuf, Vec<u8>>,
}

impl ObserverReader for FakeReader {
    fn read(&self, path: &Path, maximum: usize) -> ObserverResult<Vec<u8>> {
        let data = self
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| JenkinsObserverError::Io("missing".to_string()))?;
        if data.len() > maximum {
            return Err(invalid("Oversized read-only observer input"));
        }
        Ok(data)
    }
}

struct FakeExecute {
    queue: Value,
    builds: Vec<Value>,
}

impl ObserverExecute for FakeExecute {
    fn execute(
        &self,
        argv: &[String],
        _env: &[(String, String)],
        _timeout: f64,
    ) -> ObserverResult<Vec<u8>> {
        let action = argv[3].as_str();
        let packet = if action == "jenkins.queue-list" {
            self.queue.clone()
        } else {
            let offset: usize = argv[5].parse().unwrap();
            let page_size: usize = argv[6].parse().unwrap();
            let slice: Vec<Value> = self
                .builds
                .iter()
                .skip(offset)
                .take(page_size)
                .cloned()
                .collect();
            let truncated = offset + slice.len() < self.builds.len();
            json!({
                "job": argv[4],
                "offset": offset,
                "builds": slice,
                "truncated": truncated,
                "next_offset": if truncated { json!(offset + slice.len()) } else { Value::Null },
            })
        };
        Ok(serde_json::to_vec(&packet).unwrap())
    }
}

fn build_row(number: i64, action: &str) -> Value {
    json!({
        "number": number,
        "queue_id": 100 + number,
        "building": false,
        "result": "SUCCESS",
        "parameters": {"FORGE_ACTION_ID": action},
    })
}

fn observer(builds: Vec<Value>) -> JenkinsReadObserver<FakeExecute, FakeReader, FakeClock> {
    let binary = b"binary".to_vec();
    let cli = json!({
        "allow_mutations": false,
        "endpoint": OBSERVER_ENDPOINT,
        "observed_parameters": PUBLIC_PARAMETERS,
    });
    let cli_raw = serde_json::to_vec(&cli).unwrap();
    let config_raw = serde_json::to_vec(&json!({
        "version": 1,
        "binary": "/opt/jenkins-cli",
        "binary_sha256": sha256_hex(&binary),
        "jenkins_config": "/etc/jenkins-cli.json",
        "jenkins_config_sha256": sha256_hex(&cli_raw),
        "jobs": ["forge-native-candidate"],
        "page_size": 2,
    }))
    .unwrap();
    let mut files = Map::new();
    files.insert(PathBuf::from("/etc/observer.json"), config_raw.clone());
    files.insert(PathBuf::from("/opt/jenkins-cli"), binary);
    files.insert(PathBuf::from("/etc/jenkins-cli.json"), cli_raw);
    let factory = JenkinsReadObserverFactory::new(
        PathBuf::from("/etc/observer.json"),
        FakeExecute {
            queue: json!({"items": [], "truncated": false}),
            builds,
        },
        FakeReader { files },
        FakeClock::default(),
        "/root".to_string(),
    )
    .unwrap();
    factory.create().unwrap()
}

#[test]
fn config_parse_bounds() {
    let bad = json!({"version": 2, "binary": "/x", "binary_sha256": "a".repeat(64),
        "jenkins_config": "/y", "jenkins_config_sha256": "b".repeat(64), "jobs": ["forge-native-candidate"]});
    assert!(JenkinsReadObserverConfig::parse(&bad).is_err());
    let relative = json!({"version": 1, "binary": "x", "binary_sha256": "a".repeat(64),
        "jenkins_config": "/y", "jenkins_config_sha256": "b".repeat(64), "jobs": ["forge-native-candidate"]});
    assert!(JenkinsReadObserverConfig::parse(&relative).is_err());
}

#[test]
fn find_walks_pages_with_anchor_overlap() {
    let observer = observer(vec![
        build_row(9, "other"),
        build_row(7, "wanted"),
        build_row(5, "other"),
    ]);
    let found = observer
        .find(
            "forge-native-candidate",
            &json!({"FORGE_ACTION_ID": "wanted"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(found.0, "build");
    assert_eq!(found.1["number"], json!(7));
    let missing = observer
        .find(
            "forge-native-candidate",
            &json!({"FORGE_ACTION_ID": "absent"}),
        )
        .unwrap();
    assert!(missing.is_none());
}

#[test]
fn scope_assertion_uses_public_parameters() {
    let observer = observer(vec![]);
    let parameters: Vec<String> = PUBLIC_PARAMETERS
        .iter()
        .map(|item| item.to_string())
        .collect();
    assert!(observer
        .assert_scope("forge-native-candidate", OBSERVER_ENDPOINT, &parameters)
        .is_ok());
    assert!(observer
        .assert_scope("forge-native-candidate", "http://example/", &parameters)
        .is_err());
}

#[test]
fn find_validates_queue_items_and_correlated_build_consistency() {
    let mk = |queue: Value, builds: Vec<Value>| {
        let binary = b"binary".to_vec();
        let cli = json!({
            "allow_mutations": false,
            "endpoint": OBSERVER_ENDPOINT,
            "observed_parameters": PUBLIC_PARAMETERS,
        });
        let cli_raw = serde_json::to_vec(&cli).unwrap();
        let config_raw = serde_json::to_vec(&json!({
            "version": 1,
            "binary": "/opt/jenkins-cli",
            "binary_sha256": sha256_hex(&binary),
            "jenkins_config": "/etc/jenkins-cli.json",
            "jenkins_config_sha256": sha256_hex(&cli_raw),
            "jobs": ["forge-native-candidate"],
            "page_size": 2,
        }))
        .unwrap();
        let mut files = Map::new();
        files.insert(PathBuf::from("/etc/observer.json"), config_raw);
        files.insert(PathBuf::from("/opt/jenkins-cli"), binary);
        files.insert(PathBuf::from("/etc/jenkins-cli.json"), cli_raw);
        JenkinsReadObserverFactory::new(
            PathBuf::from("/etc/observer.json"),
            FakeExecute { queue, builds },
            FakeReader { files },
            FakeClock::default(),
            "/root".to_string(),
        )
        .unwrap()
        .create()
        .unwrap()
    };

    // 1. Consistent queued + running build correlation returns build.
    let obs_ok = mk(
        json!({
            "items": [{
                "id": 107,
                "job": "forge-native-candidate",
                "parameters": {"FORGE_ACTION_ID": "wanted"},
                "executable": {"number": 7},
            }],
            "truncated": false
        }),
        vec![build_row(7, "wanted")],
    );
    let found = obs_ok
        .find(
            "forge-native-candidate",
            &json!({"FORGE_ACTION_ID": "wanted"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(found.0, "build");

    // 2. Queue-only item returns ("queue", row).
    let obs_q = mk(
        json!({
            "items": [{
                "id": 55,
                "job": "forge-native-candidate",
                "parameters": {"FORGE_ACTION_ID": "queued-only"},
                "executable": null,
            }],
            "truncated": false
        }),
        vec![],
    );
    let q_found = obs_q
        .find(
            "forge-native-candidate",
            &json!({"FORGE_ACTION_ID": "queued-only"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(q_found.0, "queue");

    // 3. Duplicate queue IDs, bad executable, wrong job, and queue/build mismatch fail.
    let bad_dup = mk(
        json!({
            "items": [
                {"id": 1, "job": "forge-native-candidate", "parameters": {}, "executable": null},
                {"id": 1, "job": "forge-native-candidate", "parameters": {}, "executable": null}
            ],
            "truncated": false
        }),
        vec![],
    );
    assert!(bad_dup.find("forge-native-candidate", &json!({})).is_err());

    let bad_exec = mk(
        json!({
            "items": [
                {"id": 2, "job": "forge-native-candidate", "parameters": {}, "executable": {"bad": 1}}
            ],
            "truncated": false
        }),
        vec![],
    );
    assert!(bad_exec.find("forge-native-candidate", &json!({})).is_err());

    let conflict = mk(
        json!({
            "items": [{
                "id": 999,
                "job": "forge-native-candidate",
                "parameters": {"FORGE_ACTION_ID": "dup"},
                "executable": {"number": 7},
            }],
            "truncated": false
        }),
        vec![build_row(7, "dup")],
    );
    assert!(conflict
        .find("forge-native-candidate", &json!({"FORGE_ACTION_ID": "dup"}))
        .is_err());
}
