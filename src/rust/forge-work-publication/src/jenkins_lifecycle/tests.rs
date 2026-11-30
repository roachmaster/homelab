use super::*;
use std::path::Path;

struct MemoryEmitter {
    events: Vec<String>,
    fail: bool,
}

impl JenkinsEventEmitter for MemoryEmitter {
    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<(), String> {
        if self.fail {
            return Err("emit_failed".to_string());
        }
        self.events.push(event.delivery_id.clone());
        Ok(())
    }
}

fn tracker(root: &Path) -> LifecycleTracker {
    LifecycleTracker::new(
        root.to_path_buf(),
        "123e4567-e89b-12d3-a456-426614174000",
        "homelab",
        "main",
        "forge-exact-candidate",
        &"a".repeat(40),
        None,
        Some("corr-1".to_string()),
        None,
        Some("main".to_string()),
    )
}

#[test]
fn observe_records_queue_start_and_completion() {
    let root = std::env::temp_dir().join(format!("forge-lifecycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut tracker = tracker(&root);
    let recorded = tracker.observe(&json!({
        "status": "pending",
        "receipt": {"queue_id": 7},
    }));
    assert_eq!(recorded, vec!["build_queued".to_string()]);
    let recorded = tracker.observe(&json!({
        "status": "passed",
        "receipt": {"queue_id": 7, "build_number": 3, "checks": []},
    }));
    assert_eq!(
        recorded,
        vec!["build_started".to_string(), "build_completed".to_string()]
    );
    // Replays record nothing new.
    assert!(tracker
        .observe(&json!({
            "status": "passed",
            "receipt": {"queue_id": 7, "build_number": 3, "checks": []},
        }))
        .is_empty());
    // The drain sweeps action directories under its
    // root; stage this binding as its only child.
    let actions_root = std::env::temp_dir().join(format!("forge-actions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&actions_root);
    let binding = actions_root.join("binding");
    std::fs::create_dir_all(&binding).unwrap();
    for kind in LIFECYCLE_KINDS {
        std::fs::copy(
            root.join(intent_filename(kind)),
            binding.join(intent_filename(kind)),
        )
        .unwrap();
    }
    let mut drain = IntentDrain::new(
        actions_root.clone(),
        Box::new(MemoryEmitter {
            events: Vec::new(),
            fail: false,
        }),
        0.1,
    );
    let counts = drain.sweep_once(None);
    assert_eq!(counts.delivered, 3);
    assert_eq!(counts.pending, 0);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&actions_root);
}

#[test]
fn delivery_ids_are_deterministic_digests() {
    let first = lifecycle_delivery_id("action-1", "build_queued");
    assert_eq!(first, lifecycle_delivery_id("action-1", "build_queued"));
    assert_ne!(first, lifecycle_delivery_id("action-1", "build_started"));
    assert_eq!(first.len(), 64);
    assert_ne!(
        stage_delivery_id("action-1", "fmt", "stage_started"),
        lifecycle_delivery_id("action-1", "stage_started")
    );
}
