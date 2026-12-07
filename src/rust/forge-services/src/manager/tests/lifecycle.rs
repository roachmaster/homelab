//! Declarative unit lifecycle tests over a scripted system manager and owned files.

use super::super::{
    error, read_file, write_file, Service, ServiceError, ServiceManager, PROPERTIES,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const UNIT: &str = "forge-coverage.service";
const DROP_IN: &str = "40-forge.conf";
const LISTENER: &str = "127.0.0.1:9383";

struct UnitFixture {
    root: PathBuf,
    service: Service,
    manager: ServiceManager,
    steps: Arc<Mutex<VecDeque<Step>>>,
    sleeps: Arc<Mutex<Vec<Duration>>>,
}

struct Step {
    argv: Vec<String>,
    reply: Result<String, ServiceError>,
}

impl UnitFixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("forge-unit-{}-{name}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let service = Service {
            unit: UNIT.into(),
            drop_ins: vec![DROP_IN.into()],
            tcp_listeners: vec![LISTENER.into()],
        };
        let steps = Arc::new(Mutex::new(VecDeque::<Step>::new()));
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let epoch = Instant::now();
        let manager = ServiceManager {
            unit_root: root.join("managed"),
            run: {
                let steps = steps.clone();
                Arc::new(move |argv| {
                    let Step {
                        argv: expected,
                        reply,
                    } = steps
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| panic!("unexpected command {argv:?}"));
                    assert_eq!(argv, expected);
                    reply
                })
            },
            sleep: {
                let sleeps = sleeps.clone();
                Arc::new(move |delay| sleeps.lock().unwrap().push(delay))
            },
            now: {
                let sleeps = sleeps.clone();
                Arc::new(move || epoch + sleeps.lock().unwrap().iter().sum::<Duration>())
            },
        };
        Self {
            root,
            service,
            manager,
            steps,
            sleeps,
        }
    }

    fn command(&self, argv: &[&str], reply: Result<&str, &str>) {
        self.steps.lock().unwrap().push_back(Step {
            argv: argv.iter().map(|value| (*value).into()).collect(),
            reply: reply.map(str::to_owned).map_err(error),
        });
    }

    fn show(&self, response: &str) {
        let mut argv = vec!["systemctl".to_owned(), "show".to_owned(), UNIT.to_owned()];
        argv.extend(
            PROPERTIES
                .iter()
                .map(|property| format!("--property={property}")),
        );
        self.steps.lock().unwrap().push_back(Step {
            argv,
            reply: Ok(response.into()),
        });
    }

    fn verify_bundle(&self, response: Result<&str, &str>) {
        let staged = std::env::temp_dir()
            .join(format!("homelab-unit-{}", std::process::id()))
            .join(UNIT);
        self.command(
            &["systemd-analyze", "verify", staged.to_str().unwrap()],
            response,
        );
    }

    fn active(&self, listening: bool) {
        self.command(&["systemctl", "is-active", "--quiet", UNIT], Ok(""));
        let listeners = if listening {
            "LISTEN 0 128 127.0.0.1:9383 0.0.0.0:*\n"
        } else {
            "LISTEN 0 128 127.0.0.1:9384 0.0.0.0:*\n"
        };
        self.command(&["ss", "-H", "-ltn"], Ok(listeners));
    }

    fn bundle(&self, name: &str, unit: &str, options: &str) -> PathBuf {
        let directory = self.root.join(name);
        for (path, contents) in self.service.paths().iter().zip([unit, options]) {
            write_file(
                &directory.join(path),
                Some(&(contents.as_bytes().to_vec(), 0o600)),
            )
            .unwrap();
        }
        directory
    }

    fn change(&self, action: &str, bundle: Option<&Path>) -> Result<(), ServiceError> {
        let result = self.manager.change(action, &self.service, bundle);
        assert!(self.steps.lock().unwrap().is_empty());
        result
    }

    fn assert_managed(&self, unit: &str, options: &str) {
        for (path, contents) in self.service.paths().iter().zip([unit, options]) {
            assert_eq!(
                read_file(&self.manager.unit_root.join(path)).unwrap(),
                Some((contents.as_bytes().to_vec(), 0o644))
            );
        }
    }
}

impl Drop for UnitFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn declarative_change_verifies_listener_retries_and_restores_previous_bundle_on_failure() {
    let fixture = UnitFixture::new("lifecycle");
    let original = fixture.bundle("initial", "unit v1", "options v1");
    let updated = fixture.bundle("updated", "unit v2", "options v2");
    let active = "ActiveState=active\nUnitFileState=enabled\n";

    fixture.show("ActiveState=inactive\nUnitFileState=disabled\n");
    fixture.verify_bundle(Ok(""));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "enable", "--now", UNIT], Ok(""));
    fixture.active(false);
    fixture.active(true);
    fixture.change("install", Some(&original)).unwrap();
    fixture.assert_managed("unit v1", "options v1");
    assert_eq!(
        *fixture.sleeps.lock().unwrap(),
        [Duration::from_millis(250)]
    );

    fixture.show(active);
    fixture.active(true);
    fixture.change("install", Some(&original)).unwrap();
    fixture.assert_managed("unit v1", "options v1");

    fixture.show(active);
    fixture.verify_bundle(Err("invalid unit configuration"));
    assert_eq!(
        fixture.change("update", Some(&updated)).unwrap_err(),
        error("invalid unit configuration")
    );
    fixture.assert_managed("unit v1", "options v1");

    fixture.show(active);
    fixture.verify_bundle(Ok(""));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "restart", UNIT], Err("restart rejected"));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "restart", UNIT], Ok(""));
    let failure = fixture.change("update", Some(&updated)).unwrap_err();
    assert_eq!(
        failure.0,
        format!("update failed for {UNIT}. The previous unit files and service state were restored. restart rejected")
    );
    fixture.assert_managed("unit v1", "options v1");

    fixture.show(active);
    fixture.verify_bundle(Ok(""));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "restart", UNIT], Ok(""));
    fixture.active(true);
    fixture.change("update", Some(&updated)).unwrap();
    fixture.assert_managed("unit v2", "options v2");

    let runtime_enabled = "ActiveState=active\nUnitFileState=enabled-runtime\n";
    fixture.show(runtime_enabled);
    fixture.command(
        &["systemctl", "disable", "--now", "--runtime", UNIT],
        Ok(""),
    );
    fixture.command(&["systemctl", "daemon-reload"], Err("reload rejected"));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "enable", "--runtime", UNIT], Ok(""));
    fixture.command(&["systemctl", "restart", UNIT], Ok(""));
    let failure = fixture.change("delete", None).unwrap_err();
    assert_eq!(
        failure.0,
        format!("delete failed for {UNIT}. The previous unit files and service state were restored. reload rejected")
    );
    fixture.assert_managed("unit v2", "options v2");

    fixture.show(runtime_enabled);
    fixture.command(
        &["systemctl", "disable", "--now", "--runtime", UNIT],
        Ok(""),
    );
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.change("delete", None).unwrap();
    for path in fixture.service.paths() {
        assert!(!fixture.manager.unit_root.join(path).exists());
    }

    fixture.show("ActiveState=inactive\nUnitFileState=disabled\n");
    fixture.change("delete", None).unwrap();

    fixture.show("ActiveState=inactive\nUnitFileState=disabled\n");
    fixture.verify_bundle(Ok(""));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    fixture.command(&["systemctl", "enable", "--now", UNIT], Ok(""));
    for _ in 0..=40 {
        fixture.active(false);
    }
    fixture.command(&["systemctl", "disable", "--now", UNIT], Ok(""));
    fixture.command(&["systemctl", "daemon-reload"], Ok(""));
    let failure = fixture.change("install", Some(&original)).unwrap_err();
    assert_eq!(
        failure.0,
        format!("install failed for {UNIT}. The previous unit files and service state were restored. {UNIT} did not open its registered listeners: {LISTENER}")
    );
    assert_eq!(fixture.sleeps.lock().unwrap().len(), 41);
    for path in fixture.service.paths() {
        assert!(!fixture.manager.unit_root.join(path).exists());
    }
}

#[test]
fn lifecycle_rejects_units_owned_by_another_root_and_incomplete_bundles() {
    let fixture = UnitFixture::new("admission");
    let foreign = fixture.root.join("foreign").join(UNIT);
    fixture.show(&format!("FragmentPath={}\n", foreign.display()));
    assert_eq!(
        fixture.change("delete", None).unwrap_err(),
        error(format!("{UNIT} is loaded from {}.", foreign.display()))
    );

    fixture.show("");
    assert_eq!(
        fixture.change("update", None).unwrap_err(),
        error(format!("{UNIT} is absent. Use install."))
    );
    fixture.show("");
    assert_eq!(
        fixture.change("install", None).unwrap_err(),
        error("A bundle is required")
    );

    let incomplete = fixture.root.join("incomplete");
    write_file(&incomplete.join(UNIT), Some(&(b"unit".to_vec(), 0o644))).unwrap();
    fixture.show("");
    assert_eq!(
        fixture.change("install", Some(&incomplete)).unwrap_err(),
        error(format!("Bundle is missing {UNIT}.d/{DROP_IN}."))
    );
    assert!(!fixture.manager.unit_root.exists());
}
