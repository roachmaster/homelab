//! Global claim fixtures with real symlink selection and injected read-back failure.

use forge_clients::fs::{FsConfig, FsError, FsRequest, FsResponse, FsService, SystemFsClient};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::runtime_release::distribution::pvc::{
    AbiManifest, PvcBundle, ReleaseAnnouncement, ReleaseBundlePublished, SharedLibrary,
    WireContracts,
};
use forge_k8s::runtime_release::distribution::{sha256_bytes, GlobalReleasePublisher};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::event_delivery::{DeliveryError, DeliveryEvent, OutboxRelay, PublishReceipt};
use forge_work::kernel::{KernelOutboxAdapter, MemoryKernelStore, VisibilityBoundary};
use forge_work::release_publication;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

struct Readback {
    fs: SystemFsClient,
    corrupt: Option<PathBuf>,
}

impl IoClient for Readback {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, req: FsRequest) -> Result<FsResponse, FsError> {
        if matches!(&req, FsRequest::ReadBytes(path) if Some(path) == self.corrupt.as_ref()) {
            return Ok(FsResponse::Bytes(b"corrupt".to_vec()));
        }
        self.fs.execute(req)
    }
}

struct Capture {
    native: PathBuf,
    events: Mutex<Vec<ReleaseBundlePublished>>,
    broker: Mutex<Vec<DeliveryEvent>>,
    store: MemoryKernelStore,
    lose_acceptance: AtomicBool,
}

impl ReleaseAnnouncement for Capture {
    fn announce(&self, event: &ReleaseBundlePublished, manifest: &[u8]) -> Result<(), K8sError> {
        let selected = fs::read_link(self.native.join("latest")).unwrap();
        assert_eq!(
            selected,
            PathBuf::from("releases").join(&event.identity.version)
        );
        let latest = self.native.join("latest");
        assert_eq!(
            event.identity.manifest_sha256,
            sha256_bytes(&fs::read(latest.join("manifest.json")).unwrap())
        );
        assert_eq!(
            fs::read(latest.join("web/portal/main.js")).unwrap(),
            b"artifact"
        );
        assert_eq!(
            fs::read(latest.join("web/studio/manifest.json")).unwrap(),
            b"artifact"
        );
        assert!(latest.join("lib/libfixture.so").is_file());
        assert!(latest.join("abi/abi.json").is_file());
        assert!(latest.join("bin/forge-portal").is_file());
        let body = json!({"event":event,"manifest_json":std::str::from_utf8(manifest).unwrap()});
        let commit = || {
            release_publication::publish(
                &self.store,
                "mission-control",
                &event.event_id,
                serde_json::from_value(body.clone()).unwrap(),
                1_796_910_000_000,
            )
            .unwrap()
        };
        assert_eq!(
            commit(),
            commit(),
            "request replay must reuse the committed event"
        );
        if self.lose_acceptance.swap(false, Ordering::SeqCst) {
            return Err(K8sError::HttpProbe("lost acceptance response".into()));
        }
        let relay = OutboxRelay::new(
            KernelOutboxAdapter::new(self.store.clone()),
            Broker(&self.broker),
        );
        assert_eq!(relay.run_once(16).unwrap(), 1);
        assert_eq!(relay.run_once(16).unwrap(), 0);
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }
}

struct Broker<'a>(&'a Mutex<Vec<DeliveryEvent>>);

impl IoClient for Broker<'_> {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        assert_eq!(event.subject(), "forge.releases.ready");
        assert_eq!(event.stream(), "FORGE_RELEASES");
        assert_eq!(DeliveryEvent::from_payload(&event.to_payload()?)?, event);
        let mut published = self.0.lock().unwrap();
        published.push(event);
        Ok(PublishReceipt {
            stream: "FORGE_RELEASES".into(),
            sequence: published.len() as u64,
        })
    }
}

struct World {
    root: PathBuf,
    capture: Capture,
    v1: Option<ReleaseBundlePublished>,
    v2: Option<Result<ReleaseBundlePublished, K8sError>>,
}

impl Default for World {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "forge-release-pvc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let native = root.join("native");
        fs::create_dir_all(&native).unwrap();
        fs::create_dir_all(root.join("web")).unwrap();
        fs::write(root.join("artifact"), b"artifact").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("artifact"), fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            root,
            capture: Capture {
                native,
                events: Mutex::new(Vec::new()),
                broker: Mutex::new(Vec::new()),
                store: MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal),
                lose_acceptance: AtomicBool::new(false),
            },
            v1: None,
            v2: None,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl World {
    fn publish(
        &self,
        promotion_seq: u64,
        corrupt: bool,
    ) -> Result<ReleaseBundlePublished, K8sError> {
        let version = format!("{promotion_seq:06}-aaaaaaaa");
        let paths = [
            "bin/forge-portal",
            "lib/libfixture.so",
            "web/portal/manifest.json",
            "web/portal/main.js",
            "web/portal/app.wasm",
            "web/portal/worker.js",
            "web/portal/style.css",
            "web/studio/manifest.json",
            "web/studio/studio.wasm",
            "web/studio/scout-playtest.wasm",
        ];
        let publisher = GlobalReleasePublisher::new(
            FsService::from_io(Readback {
                fs: SystemFsClient::new(FsConfig::default()),
                corrupt: corrupt.then(|| {
                    self.capture
                        .native
                        .join("releases")
                        .join(&version)
                        .join("web/portal/main.js")
                }),
            }),
            self.capture.native.clone(),
            1,
        );
        publisher.publish_pvc_bundle(
            &self.root.join("web"),
            &PvcBundle {
                files: paths
                    .map(|path| (path.into(), self.root.join("artifact")))
                    .into(),
                roles: BTreeMap::from([("portal".into(), paths.map(str::to_owned).to_vec())]),
                abi: AbiManifest {
                    schema_version: 1,
                    version,
                    promotion_seq,
                    commit: "a".repeat(40),
                    abi_epoch: 12,
                    min_compatible_abi_epoch: 12,
                    rustc_version: "1.97.1".into(),
                    target_triple: "x86_64-unknown-linux-gnu".into(),
                    contracts: WireContracts {
                        forge_envelope_version: 1,
                        forge_dispatch_contract_version: 1,
                        portal_wasm_protocol_version: 19,
                        portal_wasm_abi_sha256: "b".repeat(64),
                    },
                    shared_libraries: BTreeMap::from([(
                        "libfixture.so".into(),
                        SharedLibrary {
                            soname: "libfixture.so.12".into(),
                            exported_symbols_sha256: "c".repeat(64),
                        },
                    )]),
                    coupled_roles: vec![vec!["portal".into(), "source-agent".into()]],
                },
            },
            &self.capture,
        )
    }
}

#[test]
fn publisher_verifies_both_claims_before_selection_and_announcement() {
    let steps = Steps::<World>::new()
        .given(
            "the release publisher can select a verified bundle on both claims",
            |w, _| {
                w.v1 = Some(w.publish(1, false).map_err(|e| e.to_string())?);
                Ok(())
            },
        )
        .when("a newer web artifact fails digest verification", |w, _| {
            w.v2 = Some(w.publish(2, true));
            Ok(())
        })
        .when(
            "all artifacts of a newer release pass verification",
            |w, _| {
                w.v2 = Some(w.publish(2, false));
                Ok(())
            },
        )
        .when(
            "the durable acceptance response for a newer release is lost and publication retries",
            |w, _| {
                w.capture.lose_acceptance.store(true, Ordering::SeqCst);
                ensure(
                    w.publish(2, false)
                        .unwrap_err()
                        .to_string()
                        .contains("lost acceptance"),
                    "response was received",
                )?;
                w.v2 = Some(w.publish(2, false));
                Ok(())
            },
        )
        .then(
            "one broker event identifies the selected release",
            |w, _| {
                ensure(w.v2.as_ref().unwrap().is_ok(), "retry did not recover")?;
                let published = w.capture.broker.lock().unwrap();
                ensure(
                    published.len() == 2,
                    "new release was not emitted exactly once",
                )?;
                ensure(
                    fs::read_link(w.capture.native.join("latest")).unwrap()
                        == PathBuf::from("releases/000002-aaaaaaaa"),
                    "retry lost its selection",
                )
            },
        )
        .then(
            "readers retain the previous bundle and no newer announcement is accepted",
            |w, _| {
                ensure(
                    w.v2.as_ref()
                        .unwrap()
                        .as_ref()
                        .unwrap_err()
                        .to_string()
                        .contains("read-back SHA-256 mismatch"),
                    "missing read-back failure",
                )?;
                ensure(
                    w.capture.events.lock().unwrap().as_slice() == [w.v1.clone().unwrap()],
                    "unexpected announcement",
                )?;
                ensure(
                    fs::read_link(w.capture.native.join("latest")).unwrap()
                        == PathBuf::from("releases/000001-aaaaaaaa"),
                    "selector changed",
                )
            },
        )
        .then(
            "the announcement identifies the complete bundle visible on both claims",
            |w, _| {
                let event = w.v2.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                ensure(
                    event.identity.version == "000002-aaaaaaaa",
                    "wrong release identity",
                )?;
                ensure(
                    w.capture.events.lock().unwrap().last() == Some(event),
                    "missing announcement",
                )?;
                let published = w.capture.broker.lock().unwrap();
                let payload: serde_json::Value =
                    serde_json::from_slice(&published.last().unwrap().to_payload().unwrap())
                        .unwrap();
                ensure(
                    payload["kind"] == "release.bundle.publish@1"
                        && payload["manifest_sha256"] == event.identity.manifest_sha256
                        && payload["version"] == event.identity.version
                        && payload["commit"] == event.identity.commit
                        && payload["promotion_seq"] == event.identity.promotion_seq
                        && payload["abi_epoch"] == event.identity.abi_epoch
                        && payload["roles"] == json!(["portal"]),
                    "broker payload lost bundle identity",
                )?;
                ensure(
                    fs::read_to_string(w.capture.native.join("latest.json"))
                        .unwrap()
                        .contains(&event.identity.manifest_sha256),
                    "metadata selecting a different release",
                )
            },
        );
    verify_scenarios(
        include_str!("../../features/release_pvc_publisher.feature"),
        &steps,
        &[
            "A corrupt read-back preserves the selected bundle",
            "A verified bundle is visible when its announcement arrives",
            "A lost acceptance response can be replayed",
        ],
    )
    .unwrap();
}
