//! Capability-voiced BDD saga exercising `forge-service-stager` end-to-end:
//! `GlobalReleasePublisher` -> `FORGE_RELEASES` (`ScriptedJetStreamDriver`) ->
//! `OwnedPvcStager` (`/owned/versions/<v>`, `/owned/previous`, `/owned/latest`) ->
//! `release.service.restart_request@1` (`MemoryKernelStore` + `OutboxRelay` ->
//! `FORGE_ORCHESTRATOR`), plus `mac-mini` `release.artifact.fetch@1` chunked streaming.

use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_clients::jetstream::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
use forge_clients::jetstream::JetStreamSession;
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::runtime_release::distribution::pvc::{
    AbiManifest, PvcBundle, ReleaseAnnouncement, ReleaseBundlePublished, SharedLibrary,
    WireContracts, RELEASE_STREAM, RELEASE_SUBJECT,
};
use forge_k8s::runtime_release::distribution::stager::{
    consume_one_release_delivery, ArtifactFetchChunk, ArtifactFetchRequest,
    GlobalPvcArtifactSource, OwnedActiveMetadata, OwnedPvcStager, RemoteArtifactFetchSource,
    RestartRequestReceipt, ServiceRestartRequest, ServiceStagerConfig, StageOutcome,
    ORCHESTRATOR_OWNED_GID,
};
use forge_k8s::runtime_release::distribution::{sha256_bytes, GlobalReleasePublisher};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, ORCHESTRATOR_STREAM,
};
use forge_work::kernel::{KernelOutboxAdapter, MemoryKernelStore, VisibilityBoundary};
use forge_work::release_publication;
use forge_work::release_staging::{
    self, ArtifactFetchError, ReleaseArtifactFetchRequest, ReleaseFileLookup, ReleaseFileSlice,
    ServiceRestartRequestInput,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct PublishToBroker {
    store: MemoryKernelStore,
    release_events: Mutex<Vec<Vec<u8>>>,
}

impl ReleaseAnnouncement for PublishToBroker {
    fn announce(&self, event: &ReleaseBundlePublished, manifest: &[u8]) -> Result<(), K8sError> {
        let body = json!({
            "event": event,
            "manifest_json": std::str::from_utf8(manifest).unwrap(),
        });
        release_publication::publish(
            &self.store,
            "mission-control",
            &event.event_id,
            serde_json::from_value(body).unwrap(),
            1_796_920_000_000,
        )
        .map_err(|e| K8sError::Io(e.to_string()))?;

        struct ReleaseBroker<'a>(&'a Mutex<Vec<Vec<u8>>>);
        impl IoClient for ReleaseBroker<'_> {
            type Request = DeliveryEvent;
            type Response = PublishReceipt;
            type Error = DeliveryError;

            fn execute(&self, ev: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
                assert_eq!(ev.stream(), RELEASE_STREAM);
                assert_eq!(ev.subject(), RELEASE_SUBJECT);
                let payload = ev.to_payload()?;
                let mut list = self.0.lock().unwrap();
                list.push(payload);
                Ok(PublishReceipt {
                    stream: RELEASE_STREAM.into(),
                    sequence: list.len() as u64,
                })
            }
        }
        let relay = OutboxRelay::new(
            KernelOutboxAdapter::new(self.store.clone()),
            ReleaseBroker(&self.release_events),
        );
        let _ = relay
            .run_once(16)
            .map_err(|e| K8sError::Io(e.to_string()))?;
        Ok(())
    }
}

struct OrchestratorBroker(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for OrchestratorBroker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, ev: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        assert_eq!(ev.stream(), ORCHESTRATOR_STREAM);
        assert_eq!(ev.subject(), "forge.orchestrator.restart.portal");
        assert_eq!(DeliveryEvent::from_payload(&ev.to_payload()?)?, ev);
        let mut list = self.0.lock().unwrap();
        list.push(ev);
        Ok(PublishReceipt {
            stream: ORCHESTRATOR_STREAM.into(),
            sequence: list.len() as u64,
        })
    }
}

struct KernelRestartEmitter {
    owned_root: PathBuf,
    store: MemoryKernelStore,
    orchestrator_events: Arc<Mutex<Vec<DeliveryEvent>>>,
    lose_confirmation: AtomicBool,
    order_log: Mutex<Vec<String>>,
}

impl IoClient for KernelRestartEmitter {
    type Request = ServiceRestartRequest;
    type Response = RestartRequestReceipt;
    type Error = K8sError;

    fn execute(&self, req: ServiceRestartRequest) -> Result<RestartRequestReceipt, K8sError> {
        // Prove copy + previous/latest rotation happened BEFORE restart_request emission.
        let latest = fs::read_link(self.owned_root.join("latest"))
            .map_err(|e| K8sError::Io(e.to_string()))?;
        assert_eq!(latest, PathBuf::from("versions").join(&req.target_version));
        let prev = fs::read_link(self.owned_root.join("previous")).ok();
        assert_eq!(
            prev.as_ref(),
            req.from_version
                .as_ref()
                .map(|v| PathBuf::from("versions").join(v))
                .as_ref()
        );
        assert!(self
            .owned_root
            .join("versions")
            .join(&req.target_version)
            .join("bin/forge-portal")
            .is_file());
        self.order_log
            .lock()
            .unwrap()
            .push(format!("rotated_then_emitted:{}", req.target_version));

        let req_id = req.request_id();
        let event_id = release_staging::request_service_restart(
            &self.store,
            "mission-control",
            &req_id,
            ServiceRestartRequestInput {
                service_role: req.service_role,
                namespace: req.namespace,
                deployment: req.deployment,
                from_version: req.from_version,
                target_version: req.target_version,
                promotion_seq: req.promotion_seq,
                abi_epoch: req.abi_epoch,
                staged_manifest_sha256: req.staged_manifest_sha256,
                coupled_roles: req.coupled_roles,
            },
            1_796_920_000_000,
        )
        .map_err(|e| K8sError::Io(e.to_string()))?;

        let relay = OutboxRelay::new(
            KernelOutboxAdapter::new(self.store.clone()),
            OrchestratorBroker(Arc::clone(&self.orchestrator_events)),
        );
        let _ = relay
            .run_once(16)
            .map_err(|e| K8sError::Io(e.to_string()))?;

        if self.lose_confirmation.swap(false, Ordering::SeqCst) {
            return Err(K8sError::HttpProbe(
                "lost restart confirmation response".into(),
            ));
        }
        Ok(RestartRequestReceipt {
            event_id: event_id.to_string(),
            request_id: req_id,
        })
    }
}

struct FrontDoorFetchAdapter {
    global_root: PathBuf,
}

impl IoClient for FrontDoorFetchAdapter {
    type Request = ArtifactFetchRequest;
    type Response = ArtifactFetchChunk;
    type Error = K8sError;

    fn execute(&self, req: ArtifactFetchRequest) -> Result<ArtifactFetchChunk, K8sError> {
        struct DirReader<'a>(&'a Path);
        impl IoClient for DirReader<'_> {
            type Request = ReleaseFileLookup;
            type Response = ReleaseFileSlice;
            type Error = ArtifactFetchError;
            fn execute(
                &self,
                lookup: ReleaseFileLookup,
            ) -> Result<ReleaseFileSlice, ArtifactFetchError> {
                use std::io::{Read, Seek, SeekFrom};
                let p = self
                    .0
                    .join("releases")
                    .join(&lookup.version)
                    .join(&lookup.relative_path);
                let mut file =
                    fs::File::open(&p).map_err(|e| ArtifactFetchError::Io(e.to_string()))?;
                let total_bytes = file
                    .metadata()
                    .map_err(|e| ArtifactFetchError::Io(e.to_string()))?
                    .len();
                if let Some(expected) = lookup.expected_sha256.as_deref() {
                    if lookup.relative_path != "manifest.json" {
                        let actual = release_staging::stream_sha256_hex(&mut file)?;
                        if actual != expected {
                            return Err(ArtifactFetchError::Integrity(
                                "artifact digest mismatch".into(),
                            ));
                        }
                    }
                }
                if lookup.offset > total_bytes {
                    return Err(ArtifactFetchError::Invalid(
                        "fetch offset exceeds artifact size",
                    ));
                }
                file.seek(SeekFrom::Start(lookup.offset))
                    .map_err(|e| ArtifactFetchError::Io(e.to_string()))?;
                let to_read = usize::try_from(total_bytes - lookup.offset)
                    .unwrap_or(lookup.max_bytes)
                    .min(lookup.max_bytes);
                let mut bytes = Vec::with_capacity(to_read);
                file.take(to_read as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| ArtifactFetchError::Io(e.to_string()))?;
                Ok(ReleaseFileSlice { bytes, total_bytes })
            }
        }
        let authenticated_role = req.role.clone();
        let chunk = release_staging::serve_artifact_fetch_chunk(
            &DirReader(&self.global_root),
            &authenticated_role,
            &ReleaseArtifactFetchRequest {
                version: req.version,
                role: req.role,
                artifact_path: req.artifact_path,
                manifest_sha256: req.manifest_sha256,
                offset: req.offset,
                max_bytes: req.max_bytes,
            },
        )
        .map_err(|e| K8sError::Validation(e.to_string()))?;
        Ok(ArtifactFetchChunk {
            version: chunk.version,
            role: chunk.role,
            artifact_path: chunk.artifact_path,
            manifest_sha256: chunk.manifest_sha256,
            artifact_sha256: chunk.artifact_sha256,
            offset: chunk.offset,
            total_bytes: chunk.total_bytes,
            eof: chunk.eof,
            chunk_sha256: chunk.chunk_sha256,
            data_base64: chunk.data_base64,
        })
    }
}

struct StagerWorld {
    root: PathBuf,
    global: PathBuf,
    web: PathBuf,
    owned: PathBuf,
    driver: ScriptedJetStreamDriver,
    session: JetStreamSession,
    pub_capture: PublishToBroker,
    emitter: KernelRestartEmitter,
    orchestrator_events: Arc<Mutex<Vec<DeliveryEvent>>>,
    before_snapshot: Option<BTreeSet<String>>,
    last_outcome: Option<Result<Option<StageOutcome>, K8sError>>,
}

impl Default for StagerWorld {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "forge-bdd-stager-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let global = root.join("global-release");
        let web = root.join("global-release-web");
        let owned = root.join("owned");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&web).unwrap();
        fs::create_dir_all(&owned).unwrap();
        let driver = ScriptedJetStreamDriver::new();
        let session = JetStreamSession::from_scripted(driver.clone());
        let orchestrator_events = Arc::new(Mutex::new(Vec::new()));
        Self {
            root,
            global,
            web,
            owned: owned.clone(),
            driver,
            session,
            pub_capture: PublishToBroker {
                store: MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal),
                release_events: Mutex::new(Vec::new()),
            },
            emitter: KernelRestartEmitter {
                owned_root: owned,
                store: MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal),
                orchestrator_events: Arc::clone(&orchestrator_events),
                lose_confirmation: AtomicBool::new(false),
                order_log: Mutex::new(Vec::new()),
            },
            orchestrator_events,
            before_snapshot: None,
            last_outcome: None,
        }
    }
}

impl Drop for StagerWorld {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl StagerWorld {
    fn publish_global(&self, seq: u64, commit_char: char, bin_bytes: &[u8]) -> (String, Vec<u8>) {
        let version = format!("{seq:06}-{}", commit_char.to_string().repeat(8));
        let commit = commit_char.to_string().repeat(40);
        let src = self.root.join(format!("src-{seq}"));
        fs::create_dir_all(&src).unwrap();
        let bin = src.join("forge-portal");
        fs::write(&bin, bin_bytes).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let lib = src.join("libfixture.so");
        fs::write(&lib, b"elf-lib").unwrap();
        let web_file = src.join("web.bin");
        fs::write(&web_file, format!("web-asset-{seq}").as_bytes()).unwrap();

        let paths = [
            ("bin/forge-portal", bin),
            ("lib/libfixture.so", lib),
            ("web/portal/manifest.json", web_file.clone()),
            ("web/portal/main.js", web_file.clone()),
            ("web/portal/app.wasm", web_file.clone()),
            ("web/portal/worker.js", web_file.clone()),
            ("web/portal/style.css", web_file.clone()),
            ("web/studio/manifest.json", web_file.clone()),
            ("web/studio/studio.wasm", web_file.clone()),
            ("web/studio/scout-playtest.wasm", web_file),
        ];
        let publisher = GlobalReleasePublisher::new(
            FsService::from_io(SystemFsClient::new(FsConfig::default())),
            self.global.clone(),
            1,
        );
        publisher
            .publish_pvc_bundle(
                &self.web,
                &PvcBundle {
                    abi: AbiManifest {
                        schema_version: 1,
                        version: version.clone(),
                        promotion_seq: seq,
                        commit,
                        rustc_version: "1.97.1".into(),
                        target_triple: "x86_64-unknown-linux-gnu".into(),
                        abi_epoch: 12,
                        min_compatible_abi_epoch: 12,
                        contracts: WireContracts {
                            forge_envelope_version: 1,
                            forge_dispatch_contract_version: 1,
                            portal_wasm_protocol_version: 1,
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
                    files: paths
                        .iter()
                        .map(|(k, v)| ((*k).into(), v.clone()))
                        .collect(),
                    roles: BTreeMap::from([(
                        "portal".into(),
                        vec![
                            "bin/forge-portal".into(),
                            "lib/libfixture.so".into(),
                            "web/portal/manifest.json".into(),
                            "web/portal/main.js".into(),
                        ],
                    )]),
                },
                &self.pub_capture,
            )
            .unwrap();
        let payload = self
            .pub_capture
            .release_events
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        (version, payload)
    }

    fn stager(&self) -> OwnedPvcStager<FsService> {
        OwnedPvcStager::new(
            FsService::from_io(SystemFsClient::new(FsConfig::default())),
            ServiceStagerConfig {
                role: "portal".into(),
                namespace: "mission-control".into(),
                deployment: "forge-portal".into(),
                owned_root: self.owned.clone(),
            },
        )
        .with_owned_dir_gid(test_owned_dir_gid(&self.owned))
    }

    fn stage_v1_baseline(&mut self) -> Result<(), String> {
        let (_, wire) = self.publish_global(1, 'a', b"\x7fELF-portal-v1");
        self.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
            RELEASE_STREAM,
            "portal",
            RELEASE_SUBJECT,
            wire,
        ))));
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let source = GlobalPvcArtifactSource::new(fs, self.global.clone());
        let outcome = consume_one_release_delivery(
            &self.session,
            &self.stager(),
            &source,
            &self.emitter,
            Duration::from_secs(1),
        )
        .map_err(|e| e.to_string())?;
        ensure(
            matches!(
                outcome,
                Some(StageOutcome::StagedAndRestartRequested { .. })
            ),
            "v1 baseline failed to stage",
        )?;
        self.before_snapshot = Some(snapshot_tree(&self.owned));
        Ok(())
    }
}

fn test_owned_dir_gid(owned_root: &Path) -> u32 {
    #[cfg(target_os = "linux")]
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Groups:") {
                if rest
                    .split_whitespace()
                    .filter_map(|token| token.parse::<u32>().ok())
                    .any(|gid| gid == ORCHESTRATOR_OWNED_GID)
                {
                    return ORCHESTRATOR_OWNED_GID;
                }
            }
        }
    }
    fs::metadata(owned_root).expect("stat owned root").gid()
}

fn snapshot_tree(root: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(base).unwrap().display().to_string();
            if rel == ".stager.lock" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(format!(
                    "L:{rel}->{}",
                    fs::read_link(&path).unwrap().display()
                ));
            } else if meta.is_dir() {
                out.insert(format!("D:{rel}"));
                walk(base, &path, out);
            } else {
                out.insert(format!(
                    "F:{rel}:{}",
                    sha256_bytes(&fs::read(&path).unwrap())
                ));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn service_stager_lifecycle_rotates_verified_slices_and_refuses_tampering() {
    let steps = Steps::<StagerWorld>::new()
        .given(
            "the service stager can stage verified global releases onto its owned claim",
            |w, _| w.stage_v1_baseline(),
        )
        .given(
            "a cross-node service stager can stream verified artifact chunks from the front-door fetch service",
            |w, _| {
                *w = StagerWorld::default();
                Ok(())
            },
        )
        .when(
            "a newer release announcement arrives on the durable release stream",
            |w, _| {
                let (_, wire) = w.publish_global(2, 'b', b"\x7fELF-portal-v2");
                w.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
                    RELEASE_STREAM,
                    "portal",
                    RELEASE_SUBJECT,
                    wire,
                ))));
                let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
                let source = GlobalPvcArtifactSource::new(fs, w.global.clone());
                w.last_outcome = Some(consume_one_release_delivery(
                    &w.session,
                    &w.stager(),
                    &source,
                    &w.emitter,
                    Duration::from_secs(1),
                ));
                Ok(())
            },
        )
        .when(
            "a newer global release artifact has been tampered with before staging",
            |w, _| {
                let (v2_ver, wire) = w.publish_global(2, 'b', b"\x7fELF-portal-v2");
                fs::write(
                    w.global
                        .join("releases")
                        .join(&v2_ver)
                        .join("bin/forge-portal"),
                    b"\x7fELF-TAMPERED-GLOBAL",
                )
                .unwrap();
                w.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
                    RELEASE_STREAM,
                    "portal",
                    RELEASE_SUBJECT,
                    wire,
                ))));
                let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
                let source = GlobalPvcArtifactSource::new(fs, w.global.clone());
                w.last_outcome = Some(consume_one_release_delivery(
                    &w.session,
                    &w.stager(),
                    &source,
                    &w.emitter,
                    Duration::from_secs(1),
                ));
                Ok(())
            },
        )
        .when(
            "the cross-node stager consumes a newer release announcement over chunked fetch",
            |w, _| {
                let (_, wire) = w.publish_global(
                    2,
                    'c',
                    b"\x7fELF-mac-mini-streamed-binary-payload-across-multiple-chunks",
                );
                w.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
                    RELEASE_STREAM,
                    "portal",
                    RELEASE_SUBJECT,
                    wire,
                ))));
                let remote = RemoteArtifactFetchSource::new(
                    FrontDoorFetchAdapter {
                        global_root: w.global.clone(),
                    },
                    "portal",
                    16,
                );
                w.last_outcome = Some(consume_one_release_delivery(
                    &w.session,
                    &w.stager(),
                    &remote,
                    &w.emitter,
                    Duration::from_secs(1),
                ));
                Ok(())
            },
        )
        .when(
            "the durable restart confirmation response is lost and the release delivery is redelivered",
            |w, _| {
                let (_, wire) = w.publish_global(2, 'd', b"\x7fELF-portal-v2-replay");
                w.emitter.lose_confirmation.store(true, Ordering::SeqCst);
                w.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
                    RELEASE_STREAM,
                    "portal",
                    RELEASE_SUBJECT,
                    wire.clone(),
                ))));
                let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
                let source = GlobalPvcArtifactSource::new(fs, w.global.clone());
                let first = consume_one_release_delivery(
                    &w.session,
                    &w.stager(),
                    &source,
                    &w.emitter,
                    Duration::from_secs(1),
                );
                ensure(
                    first
                        .unwrap_err()
                        .to_string()
                        .contains("lost restart confirmation"),
                    "expected simulated lost confirmation error",
                )?;
                // Redeliver the exact same FORGE_RELEASES message.
                w.driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
                    RELEASE_STREAM,
                    "portal",
                    RELEASE_SUBJECT,
                    wire,
                ))));
                w.last_outcome = Some(consume_one_release_delivery(
                    &w.session,
                    &w.stager(),
                    &source,
                    &w.emitter,
                    Duration::from_secs(1),
                ));
                Ok(())
            },
        )
        .then(
            "the owned claim holds the verified version with previous and latest rotated before one orchestrator restart event is emitted and acknowledged",
            |w, _| {
                let out = w.last_outcome.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                ensure(
                    matches!(
                        out,
                        Some(StageOutcome::StagedAndRestartRequested {
                            from_version: Some(ref prev),
                            ref target_version,
                            ..
                        }) if prev == "000001-aaaaaaaa" && target_version == "000002-bbbbbbbb"
                    ),
                    "expected v1 -> v2 staged outcome",
                )?;
                ensure(
                    fs::read_link(w.owned.join("previous")).unwrap()
                        == PathBuf::from("versions/000001-aaaaaaaa")
                        && fs::read_link(w.owned.join("latest")).unwrap()
                            == PathBuf::from("versions/000002-bbbbbbbb"),
                    "symlinks did not rotate properly",
                )?;
                let active: OwnedActiveMetadata =
                    serde_json::from_slice(&fs::read(w.owned.join("active.json")).unwrap()).unwrap();
                ensure(active.version == "000002-bbbbbbbb", "active.json mismatch")?;
                let events = w.orchestrator_events.lock().unwrap();
                ensure(events.len() == 2, "expected 1 baseline + 1 upgrade restart event")?;
                let payload: Value =
                    serde_json::from_slice(&events.last().unwrap().to_payload().unwrap()).unwrap();
                ensure(
                    payload["kind"] == "release.service.restart_request@1"
                        && payload["service_role"] == "portal"
                        && payload["from_version"] == "000001-aaaaaaaa"
                        && payload["target_version"] == "000002-bbbbbbbb"
                        && payload["promotion_seq"] == 2
                        && payload["abi_epoch"] == 12
                        && payload["coupled_roles"] == json!([["portal", "source-agent"]]),
                    "unexpected orchestrator restart payload",
                )?;
                ensure(
                    w.driver.ack_actions() == vec![AckAction::DoubleAck, AckAction::DoubleAck],
                    "expected both deliveries acknowledged",
                )
            },
        )
        .then(
            "the owned release versions and selectors stay unchanged with no restart event and the broker delivery remains unacknowledged",
            |w, _| {
                let err = w
                    .last_outcome
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap_err()
                    .to_string();
                ensure(
                    err.contains("failed manifest SHA-256 verification"),
                    "expected tamper refusal error",
                )?;
                ensure(
                    snapshot_tree(&w.owned) == *w.before_snapshot.as_ref().unwrap(),
                    "tampered global artifact mutated /owned",
                )?;
                ensure(
                    w.orchestrator_events.lock().unwrap().len() == 1,
                    "tampered release must not emit a restart event",
                )?;
                ensure(
                    w.driver.ack_actions() == vec![AckAction::DoubleAck],
                    "tampered delivery must remain unacknowledged",
                )
            },
        )
        .then(
            "the owned claim points latest at the verified streamed version and records one orchestrator restart event",
            |w, _| {
                let out = w.last_outcome.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                ensure(
                    matches!(
                        out,
                        Some(StageOutcome::StagedAndRestartRequested {
                            ref target_version,
                            ..
                        }) if target_version == "000002-cccccccc"
                    ),
                    "expected streamed v2 staged outcome",
                )?;
                ensure(
                    fs::read_link(w.owned.join("latest")).unwrap()
                        == PathBuf::from("versions/000002-cccccccc"),
                    "latest symlink not pointing at streamed version",
                )?;
                ensure(
                    fs::read(w.owned.join("latest/bin/forge-portal")).unwrap()
                        == b"\x7fELF-mac-mini-streamed-binary-payload-across-multiple-chunks",
                    "streamed binary bytes mismatch",
                )?;
                let events = w.orchestrator_events.lock().unwrap();
                ensure(
                    events.len() == 1
                        && matches!(events[0].kind, DeliveryKind::ServiceRestartRequest(_)),
                    "expected one orchestrator restart event",
                )?;
                ensure(
                    w.driver.ack_actions() == vec![AckAction::DoubleAck],
                    "streamed delivery not acknowledged",
                )
            },
        )
        .then(
            "one orchestrator restart event exists for the rotated version and the redelivery is acknowledged",
            |w, _| {
                let out = w.last_outcome.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                ensure(
                    matches!(
                        out,
                        Some(StageOutcome::AlreadyActive {
                            ref version,
                            replayed_restart_request: true,
                        }) if version == "000002-dddddddd"
                    ),
                    "expected idempotent replay recovery",
                )?;
                ensure(
                    w.orchestrator_events.lock().unwrap().len() == 2,
                    "redelivery must not duplicate orchestrator event",
                )?;
                ensure(
                    w.driver.ack_actions() == vec![AckAction::DoubleAck, AckAction::DoubleAck],
                    "redelivery must be acknowledged once replay succeeds",
                )
            },
        );

    verify_scenarios(
        include_str!("../../features/release_pvc_stager.feature"),
        &steps,
        &[
            "Verified global release stages into owned versions, rotates symlinks, and emits a restart request",
            "Tampered global artifact is refused without mutating owned release versions or selectors",
            "Cross-node Mac mini streams verified chunks and stages onto owned storage",
            "Lost restart request confirmation replays idempotently without duplicating orchestrator events",
        ],
    )
    .unwrap();
}
