//! Offline unit tests proving version copy -> crash-safe latest/previous rotation ->
//! restart_request emission ordering, tamper refusal (no owned release-state mutation
//! beyond the claim-local `.stager.lock`), `mac-mini` `release.artifact.fetch@1`
//! streaming, and `FORGE_RELEASES` ack gating.

use super::*;
use crate::runtime_release::distribution::pvc::{
    AbiManifest, PvcBundle, ReleaseAnnouncement, ReleaseBundlePublished, SharedLibrary,
    WireContracts,
};
use crate::runtime_release::distribution::GlobalReleasePublisher;
use forge_clients::fs::{FsConfig, FsError, FsRequest, FsResponse, FsService, SystemFsClient};
use forge_clients::jetstream::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

struct TempEnv {
    root: PathBuf,
    global: PathBuf,
    web: PathBuf,
    owned: PathBuf,
}

impl TempEnv {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "forge-stager-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let global = root.join("global-release");
        let web = root.join("global-release-web");
        let owned = root.join("owned");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&web).unwrap();
        fs::create_dir_all(&owned).unwrap();
        Self {
            root,
            global,
            web,
            owned,
        }
    }

    fn publish_release(
        &self,
        seq: u64,
        commit_char: char,
        bin_bytes: &[u8],
    ) -> ReleaseReadyAnnouncement {
        let version = format!("{seq:06}-{}", commit_char.to_string().repeat(8));
        let commit = commit_char.to_string().repeat(40);
        let src = self.root.join(format!("src-{seq}"));
        fs::create_dir_all(&src).unwrap();
        let bin = src.join("forge-portal");
        fs::write(&bin, bin_bytes).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let lib = src.join("libfixture.so");
        fs::write(&lib, b"elf-shared-lib").unwrap();
        let web_file = src.join("web.bin");
        fs::write(&web_file, format!("web-v{seq}").as_bytes()).unwrap();

        let paths = [
            ("bin/forge-portal", bin.clone()),
            ("lib/libfixture.so", lib.clone()),
            ("web/portal/manifest.json", web_file.clone()),
            ("web/portal/main.js", web_file.clone()),
            ("web/portal/app.wasm", web_file.clone()),
            ("web/portal/worker.js", web_file.clone()),
            ("web/portal/style.css", web_file.clone()),
            ("web/studio/manifest.json", web_file.clone()),
            ("web/studio/studio.wasm", web_file.clone()),
            ("web/studio/scout-playtest.wasm", web_file),
        ];
        struct NoopAnnounce;
        impl ReleaseAnnouncement for NoopAnnounce {
            fn announce(&self, _: &ReleaseBundlePublished, _: &[u8]) -> Result<(), K8sError> {
                Ok(())
            }
        }
        let publisher = GlobalReleasePublisher::new(
            FsService::from_io(SystemFsClient::new(FsConfig::default())),
            self.global.clone(),
            1,
        );
        let published = publisher
            .publish_pvc_bundle(
                &self.web,
                &PvcBundle {
                    abi: AbiManifest {
                        schema_version: 1,
                        version,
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
                &NoopAnnounce,
            )
            .unwrap();
        ReleaseReadyAnnouncement {
            schema_version: 1,
            event_id: format!("00000000-0000-4000-8000-{seq:012}"),
            kind: RELEASE_BUNDLE_KIND.into(),
            version: published.identity.version,
            promotion_seq: published.identity.promotion_seq,
            commit: published.identity.commit,
            abi_epoch: published.identity.abi_epoch,
            manifest_sha256: published.identity.manifest_sha256,
            roles: published.roles.into_keys().collect(),
        }
    }
}

impl Drop for TempEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct OrderedEmitter {
    owned: PathBuf,
    emitted: Mutex<Vec<ServiceRestartRequest>>,
    observed_symlinks: Mutex<Vec<(Option<PathBuf>, PathBuf)>>,
    fail_once: AtomicBool,
}

impl OrderedEmitter {
    fn new(owned: PathBuf) -> Self {
        Self {
            owned,
            emitted: Mutex::new(Vec::new()),
            observed_symlinks: Mutex::new(Vec::new()),
            fail_once: AtomicBool::new(false),
        }
    }
}

impl IoClient for OrderedEmitter {
    type Request = ServiceRestartRequest;
    type Response = RestartRequestReceipt;
    type Error = K8sError;

    fn execute(&self, req: ServiceRestartRequest) -> Result<RestartRequestReceipt, K8sError> {
        // Assert at emission time that version copy + symlink rotation ALREADY happened.
        let latest =
            fs::read_link(self.owned.join("latest")).expect("latest must exist before emit");
        assert_eq!(latest, PathBuf::from("versions").join(&req.target_version));
        let prev = fs::read_link(self.owned.join("previous")).ok();
        assert_eq!(
            prev.as_ref(),
            req.from_version
                .as_ref()
                .map(|v| PathBuf::from("versions").join(v))
                .as_ref()
        );
        assert!(self
            .owned
            .join("versions")
            .join(&req.target_version)
            .join("bin/forge-portal")
            .is_file());
        self.observed_symlinks.lock().unwrap().push((prev, latest));
        if self.fail_once.swap(false, Ordering::SeqCst) {
            return Err(K8sError::HttpProbe("transient dispatch outage".into()));
        }
        let receipt = RestartRequestReceipt {
            event_id: format!("evt-{}", req.target_version),
            request_id: req.request_id(),
        };
        self.emitted.lock().unwrap().push(req);
        Ok(receipt)
    }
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
                let target = fs::read_link(&path).unwrap();
                out.insert(format!("L:{rel}->{}", target.display()));
            } else if meta.is_dir() {
                out.insert(format!("D:{rel}"));
                walk(base, &path, out);
            } else {
                let digest = sha256_bytes(&fs::read(&path).unwrap());
                out.insert(format!("F:{rel}:{digest}"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn stages_versions_rotates_previous_and_latest_and_emits_restart_in_order() {
    let env = TempEnv::new("order");
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());

    let out1 = stager.stage_release(&v1, &source, &emitter).unwrap();
    assert!(matches!(
        out1,
        StageOutcome::StagedAndRestartRequested {
            from_version: None,
            ref target_version,
            ..
        } if target_version == &v1.version
    ));
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert!(fs::symlink_metadata(env.owned.join("previous")).is_err());

    let out2 = stager.stage_release(&v2, &source, &emitter).unwrap();
    assert!(matches!(
        out2,
        StageOutcome::StagedAndRestartRequested {
            from_version: Some(ref prev),
            ref target_version,
            ..
        } if prev == &v1.version && target_version == &v2.version
    ));
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read(env.owned.join("latest/bin/forge-portal")).unwrap(),
        b"\x7fELF-portal-v2"
    );
    assert_eq!(
        fs::read(env.owned.join("previous/bin/forge-portal")).unwrap(),
        b"\x7fELF-portal-v1"
    );
    let active: OwnedActiveMetadata =
        serde_json::from_slice(&fs::read(env.owned.join("active.json")).unwrap()).unwrap();
    assert_eq!(active.version, v2.version);
    assert_eq!(active.manifest_sha256, v2.manifest_sha256);

    let emitted = emitter.emitted.lock().unwrap();
    assert_eq!(emitted.len(), 2);
    assert_eq!(emitted[0].from_version, None);
    assert_eq!(emitted[0].target_version, v1.version);
    assert_eq!(emitted[0].promotion_seq, 1);
    assert_eq!(
        emitted[0].coupled_roles,
        vec![vec!["portal".to_string(), "source-agent".to_string()]]
    );
    assert_eq!(
        emitted[1].from_version.as_deref(),
        Some(v1.version.as_str())
    );
    assert_eq!(emitted[1].target_version, v2.version);
    assert_eq!(emitted[1].promotion_seq, 2);
    assert_eq!(emitted[1].staged_manifest_sha256, v2.manifest_sha256);
    assert_eq!(
        emitted[1].coupled_roles,
        vec![vec!["portal".to_string(), "source-agent".to_string()]]
    );
    assert!(!env.owned.join(".rotation.intent").exists());
    assert!(env
        .owned
        .join("staged")
        .read_dir()
        .unwrap()
        .next()
        .is_none());
}

#[test]
fn tampered_global_artifact_is_refused_without_mutating_owned_release_state() {
    let env = TempEnv::new("tamper");
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());
    stager.stage_release(&v1, &source, &emitter).unwrap();
    let before = snapshot_tree(&env.owned);

    // Tamper the global v2 binary after publication.
    fs::write(
        env.global
            .join("releases")
            .join(&v2.version)
            .join("bin/forge-portal"),
        b"\x7fELF-TAMPERED",
    )
    .unwrap();

    let err = stager.stage_release(&v2, &source, &emitter).unwrap_err();
    assert!(err
        .to_string()
        .contains("failed manifest SHA-256 verification"));
    assert_eq!(
        snapshot_tree(&env.owned),
        before,
        "/owned must not mutate on tamper"
    );
    assert_eq!(emitter.emitted.lock().unwrap().len(), 1);
}

#[test]
fn local_readback_corruption_cleans_staging_and_preserves_previous_latest() {
    let env = TempEnv::new("readback");
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let sys = SystemFsClient::new(FsConfig::default());
    let clean_fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(clean_fs.clone(), env.global.clone());
    let config = ServiceStagerConfig {
        role: "portal".into(),
        namespace: "mission-control".into(),
        deployment: "forge-portal".into(),
        owned_root: env.owned.clone(),
    };
    let emitter = OrderedEmitter::new(env.owned.clone());
    OwnedPvcStager::new(clean_fs, config.clone())
        .with_owned_dir_gid(test_owned_dir_gid())
        .stage_release(&v1, &source, &emitter)
        .unwrap();

    struct CorruptOwnedReadback {
        fs: SystemFsClient,
        corrupt_path: PathBuf,
    }
    impl IoClient for CorruptOwnedReadback {
        type Request = FsRequest;
        type Response = FsResponse;
        type Error = FsError;
        fn execute(&self, req: FsRequest) -> Result<FsResponse, FsError> {
            if matches!(&req, FsRequest::ReadBytes(p) if p == &self.corrupt_path) {
                return Ok(FsResponse::Bytes(b"corrupt-local-disk".to_vec()));
            }
            self.fs.execute(req)
        }
    }
    let corrupt_stager = OwnedPvcStager::new(
        FsService::from_io(CorruptOwnedReadback {
            fs: sys,
            corrupt_path: env
                .owned
                .join("staged")
                .join(&v2.version)
                .join("bin/forge-portal"),
        }),
        config,
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let err = corrupt_stager
        .stage_release(&v2, &source, &emitter)
        .unwrap_err();
    assert!(err.to_string().contains("owned read-back SHA-256 mismatch"));
    assert!(!env.owned.join("staged").join(&v2.version).exists());
    assert!(!env.owned.join("versions").join(&v2.version).exists());
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert_eq!(emitter.emitted.lock().unwrap().len(), 1);
}

#[test]
fn mac_mini_remote_artifact_fetch_streams_verified_chunks_and_refuses_tampered_chunk() {
    let env = TempEnv::new("macfetch");
    let payload = b"mac-mini-release-binary-payload-spanning-multiple-chunks".to_vec();
    let v1 = env.publish_release(1, 'c', &payload);

    struct LocalChunkServer {
        global: PathBuf,
        corrupt_chunk: Arc<AtomicBool>,
    }
    impl IoClient for LocalChunkServer {
        type Request = ArtifactFetchRequest;
        type Response = ArtifactFetchChunk;
        type Error = K8sError;

        fn execute(&self, req: ArtifactFetchRequest) -> Result<ArtifactFetchChunk, K8sError> {
            let full = fs::read(
                self.global
                    .join("releases")
                    .join(&req.version)
                    .join(&req.artifact_path),
            )
            .map_err(|e| K8sError::Io(e.to_string()))?;
            let start = req.offset as usize;
            let end = (start + req.max_bytes).min(full.len());
            let mut slice = full[start..end].to_vec();
            let real_sha = sha256_bytes(&slice);
            if self.corrupt_chunk.load(Ordering::SeqCst) && req.artifact_path == "bin/forge-portal"
            {
                slice[0] ^= 0xff;
            }
            Ok(ArtifactFetchChunk {
                version: req.version,
                role: req.role,
                artifact_path: req.artifact_path,
                manifest_sha256: req.manifest_sha256,
                artifact_sha256: sha256_bytes(&full),
                offset: req.offset,
                total_bytes: full.len() as u64,
                eof: end == full.len(),
                chunk_sha256: real_sha,
                data_base64: encode_base64_for_test(&slice),
            })
        }
    }

    let corrupt_flag = Arc::new(AtomicBool::new(true));
    let server = LocalChunkServer {
        global: env.global.clone(),
        corrupt_chunk: Arc::clone(&corrupt_flag),
    };
    let remote = RemoteArtifactFetchSource::new(server, "portal", 12);
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mac-egress".into(),
            deployment: "forge-mac-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());

    let bad = stager.stage_release(&v1, &remote, &emitter).unwrap_err();
    assert!(bad.to_string().contains("chunk SHA-256 mismatch"));
    assert!(snapshot_tree(&env.owned).is_empty());

    corrupt_flag.store(false, Ordering::SeqCst);
    let ok = stager.stage_release(&v1, &remote, &emitter).unwrap();
    assert!(matches!(ok, StageOutcome::StagedAndRestartRequested { .. }));
    assert_eq!(
        fs::read(env.owned.join("latest/bin/forge-portal")).unwrap(),
        payload
    );
}

#[test]
fn jetstream_consumer_acks_only_after_restart_request_confirmation() {
    let env = TempEnv::new("jetstream");
    let v1 = env.publish_release(1, 'd', b"\x7fELF-portal-js-v1");
    let v2 = env.publish_release(2, 'e', b"\x7fELF-portal-js-v2");
    fs::write(
        env.global
            .join("releases")
            .join(&v2.version)
            .join("bin/forge-portal"),
        b"tampered",
    )
    .unwrap();

    let driver = ScriptedJetStreamDriver::new();
    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        RELEASE_STREAM,
        "portal",
        RELEASE_SUBJECT,
        serde_json::to_vec(&v1).unwrap(),
    ))));
    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        RELEASE_STREAM,
        "portal",
        RELEASE_SUBJECT,
        serde_json::to_vec(&v2).unwrap(),
    ))));
    let session = JetStreamSession::from_scripted(driver.clone());
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());

    let first =
        consume_one_release_delivery(&session, &stager, &source, &emitter, Duration::from_secs(1))
            .unwrap();
    assert!(matches!(
        first,
        Some(StageOutcome::StagedAndRestartRequested { .. })
    ));
    assert_eq!(driver.ack_actions(), vec![AckAction::DoubleAck]);

    let second =
        consume_one_release_delivery(&session, &stager, &source, &emitter, Duration::from_secs(1));
    assert!(second.is_err());
    assert_eq!(
        driver.ack_actions(),
        vec![AckAction::DoubleAck],
        "tampered delivery must remain unacknowledged"
    );
}

#[test]
fn interruption_between_selector_renames_preserves_rollback_invariant_and_recovers() {
    let env = TempEnv::new("rotate-interrupt");
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let v3 = env.publish_release(3, 'c', b"\x7fELF-portal-v3");
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());

    stager.stage_release(&v1, &source, &emitter).unwrap();
    stager.stage_release(&v2, &source, &emitter).unwrap();
    assert_eq!(emitter.emitted.lock().unwrap().len(), 2);

    // Inject crash RIGHT BETWEEN Rename 1 (`latest` := v3) and Rename 2 (`previous` := v2).
    let interrupted = stager
        .stage_release_with_hook(&v3, &source, &emitter, |owned_root| {
            let latest = fs::read_link(owned_root.join("latest")).unwrap();
            let previous = fs::read_link(owned_root.join("previous")).unwrap();
            assert_eq!(latest, PathBuf::from("versions").join(&v3.version));
            assert_eq!(previous, PathBuf::from("versions").join(&v1.version));
            assert_ne!(
                previous, latest,
                "interruption between renames must never persist previous == latest"
            );
            assert!(owned_root.join(".rotation.intent").is_file());
            Err(K8sError::Io(
                "simulated crash between selector renames".into(),
            ))
        })
        .unwrap_err();
    assert!(interrupted
        .to_string()
        .contains("simulated crash between selector renames"));

    // Confirm on-disk state at interruption: rollback target v1 is intact, previous != latest,
    // and NO restart request was emitted for v3.
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v3.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert!(env.owned.join(".rotation.intent").is_file());
    assert_eq!(emitter.emitted.lock().unwrap().len(), 2);

    // Replay v3 (simulating restart + broker redelivery): recovery completes `previous` := v2,
    // clears `.rotation.intent`, syncs `/owned`, and emits one restart request with from_version = v2.
    let recovered = stager.stage_release(&v3, &source, &emitter).unwrap();
    assert_eq!(
        recovered,
        StageOutcome::AlreadyActive {
            version: v3.version.clone(),
            replayed_restart_request: true,
        }
    );
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v3.version)
    );
    assert!(!env.owned.join(".rotation.intent").exists());

    let emitted = emitter.emitted.lock().unwrap();
    assert_eq!(emitted.len(), 3);
    assert_eq!(
        emitted[2].from_version.as_deref(),
        Some(v2.version.as_str())
    );
    assert_eq!(emitted[2].target_version, v3.version);
    assert_eq!(emitted[2].promotion_seq, 3);
    assert_eq!(
        emitted[2].coupled_roles,
        vec![vec!["portal".to_string(), "source-agent".to_string()]]
    );
}

#[test]
fn startup_recovery_restores_previous_after_first_rotation_interruption_and_cleans_unstarted_intent(
) {
    let env = TempEnv::new("rotate-boot-recover");
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(test_owned_dir_gid());
    let emitter = OrderedEmitter::new(env.owned.clone());

    stager.stage_release(&v1, &source, &emitter).unwrap();
    // Simulate crash between Rename 1 and Rename 2 on v1 -> v2 (before `previous` existed).
    let err = stager
        .stage_release_with_hook(&v2, &source, &emitter, |_| {
            Err(K8sError::Io("crash before previous link creation".into()))
        })
        .unwrap_err();
    assert!(err.to_string().contains("crash before previous"));
    assert!(fs::symlink_metadata(env.owned.join("previous")).is_err());
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );

    // Explicit startup recovery repairs `previous` := v1 before any delivery arrives.
    stager.recover_pending_rotation().unwrap();
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert!(!env.owned.join(".rotation.intent").exists());

    // Replay v2 emits restart once with active.json synced and from_version = v1.
    fs::remove_file(env.owned.join("active.json")).unwrap();
    let replayed = stager.stage_release(&v2, &source, &emitter).unwrap();
    assert_eq!(
        replayed,
        StageOutcome::AlreadyActive {
            version: v2.version.clone(),
            replayed_restart_request: true,
        }
    );
    assert_eq!(
        fs::read_link(env.owned.join("active.json")).unwrap(),
        PathBuf::from("latest/active.json")
    );

    // Unstarted intent (crash before Rename 1) is cleanly discarded without touching selectors.
    write_rotation_intent(
        &env.owned,
        &RotationIntent {
            from_version: Some(v2.version.clone()),
            target_version: "000003-cccccccc".into(),
        },
    )
    .unwrap();
    stager.recover_pending_rotation().unwrap();
    assert!(!env.owned.join(".rotation.intent").exists());
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
}

fn dir_mode(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
        .permissions()
        .mode()
        & 0o7777
}

fn dir_gid(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
        .gid()
}

fn process_gids() -> (u32, Vec<u32>) {
    let primary = fs::metadata("/proc/self").expect("stat /proc/self").gid();
    let status = fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
    let mut groups = vec![primary];
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Groups:") {
            for token in rest.split_whitespace() {
                if let Ok(g) = token.parse::<u32>() {
                    if !groups.contains(&g) {
                        groups.push(g);
                    }
                }
            }
        }
    }
    (primary, groups)
}

fn test_owned_dir_gid() -> u32 {
    let (primary, groups) = process_gids();
    if groups.contains(&ORCHESTRATOR_OWNED_GID) {
        ORCHESTRATOR_OWNED_GID
    } else {
        primary
    }
}

fn non_member_gid() -> u32 {
    let (_, groups) = process_gids();
    (ORCHESTRATOR_OWNED_GID..)
        .find(|gid| !groups.contains(gid))
        .expect("must find a gid outside process supplementary groups")
}

fn alternate_member_gid(target_gid: u32) -> Option<u32> {
    let (_, groups) = process_gids();
    groups.into_iter().find(|&g| g != target_gid)
}

#[test]
fn staged_owned_directories_carry_mode_2775_and_repair_legacy_0755_trees() {
    let env = TempEnv::new("dir-mode-2775");
    // Start with a 0755 owned root (no setgid, no group-write) matching pre-fix PVCs.
    fs::set_permissions(&env.owned, fs::Permissions::from_mode(0o755)).unwrap();

    let expected_gid = test_owned_dir_gid();
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let v3 = env.publish_release(3, 'c', b"\x7fELF-portal-v3");
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(expected_gid);
    let emitter = OrderedEmitter::new(env.owned.clone());

    // 1. Fresh stage creates owned root, versions/, versions/<v1>/, bin/, abi/, lib/, web/,
    //    web/portal/, staged/, and .restart-requested/ with mode 0o2775 and target GID while
    //    leaving file modes unchanged.
    stager.stage_release(&v1, &source, &emitter).unwrap();
    let v1_dir = env.owned.join("versions").join(&v1.version);
    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        env.owned.join("staged"),
        env.owned.join(".restart-requested"),
        v1_dir.clone(),
        v1_dir.join("bin"),
        v1_dir.join("abi"),
        v1_dir.join("lib"),
        v1_dir.join("web"),
        v1_dir.join("web/portal"),
    ] {
        assert_eq!(
            dir_mode(&dir),
            0o2775,
            "expected 0o2775 on {}",
            dir.display()
        );
        assert_eq!(
            dir_gid(&dir),
            expected_gid,
            "expected gid {expected_gid} on {}",
            dir.display()
        );
    }
    assert_eq!(dir_mode(&v1_dir.join("bin/forge-portal")), 0o755);
    assert_eq!(dir_mode(&v1_dir.join("abi/abi.json")), 0o644);
    assert_eq!(dir_mode(&v1_dir.join("lib/libfixture.so")), 0o644);
    assert_eq!(dir_mode(&v1_dir.join("web/portal/manifest.json")), 0o644);

    // 2. Simulate legacy 0755 trees staged by an older binary, then stage v2:
    //    both the newly staged v2 tree AND the pre-existing v1/versions/owned dirs are repaired.
    let legacy_dirs = [
        env.owned.clone(),
        env.owned.join("versions"),
        v1_dir.clone(),
        v1_dir.join("bin"),
        v1_dir.join("abi"),
        v1_dir.join("lib"),
        v1_dir.join("web"),
        v1_dir.join("web/portal"),
    ];
    let alt_gid = alternate_member_gid(expected_gid);
    for dir in &legacy_dirs {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(other) = alt_gid {
            chown(dir, None, Some(other)).unwrap();
        }
    }
    stager.stage_release(&v2, &source, &emitter).unwrap();
    let v2_dir = env.owned.join("versions").join(&v2.version);
    for dir in legacy_dirs.iter().cloned().chain([
        v2_dir.clone(),
        v2_dir.join("bin"),
        v2_dir.join("abi"),
        v2_dir.join("lib"),
        v2_dir.join("web"),
        v2_dir.join("web/portal"),
    ]) {
        assert_eq!(
            dir_mode(&dir),
            0o2775,
            "expected 0o2775 repair after staging v2 on {}",
            dir.display()
        );
        assert_eq!(
            dir_gid(&dir),
            expected_gid,
            "expected gid {expected_gid} repair after staging v2 on {}",
            dir.display()
        );
    }

    // 3. AlreadyActive replay path also repairs downgraded 0755 directories and GID.
    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        v2_dir.clone(),
        v2_dir.join("bin"),
    ] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(other) = alt_gid {
            chown(&dir, None, Some(other)).unwrap();
        }
    }
    let replay = stager.stage_release(&v2, &source, &emitter).unwrap();
    assert!(matches!(replay, StageOutcome::AlreadyActive { .. }));
    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        v2_dir.clone(),
        v2_dir.join("bin"),
    ] {
        assert_eq!(
            dir_mode(&dir),
            0o2775,
            "expected 0o2775 repair on AlreadyActive replay for {}",
            dir.display()
        );
        assert_eq!(
            dir_gid(&dir),
            expected_gid,
            "expected gid {expected_gid} repair on AlreadyActive replay for {}",
            dir.display()
        );
    }

    // 4. Existing-version_dir activation path (reusing an already-staged version dir) also repairs.
    stager.stage_release(&v3, &source, &emitter).unwrap();
    let v3_dir = env.owned.join("versions").join(&v3.version);
    fs::remove_file(env.owned.join("latest")).unwrap();
    std::os::unix::fs::symlink(
        Path::new("versions").join(&v2.version),
        env.owned.join("latest"),
    )
    .unwrap();
    fs::remove_file(env.owned.join(".restart-requested").join(&v3.version)).unwrap();
    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        v3_dir.clone(),
        v3_dir.join("bin"),
    ] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(other) = alt_gid {
            chown(&dir, None, Some(other)).unwrap();
        }
    }
    let reused = stager.stage_release(&v3, &source, &emitter).unwrap();
    assert!(matches!(
        reused,
        StageOutcome::StagedAndRestartRequested { .. }
    ));
    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        v3_dir.clone(),
        v3_dir.join("bin"),
    ] {
        assert_eq!(
            dir_mode(&dir),
            0o2775,
            "expected 0o2775 repair on reused version_dir for {}",
            dir.display()
        );
        assert_eq!(
            dir_gid(&dir),
            expected_gid,
            "expected gid {expected_gid} repair on reused version_dir for {}",
            dir.display()
        );
    }
}

#[test]
fn boot_recovery_repairs_legacy_owned_tree_modes_and_enforces_orchestrator_gid() {
    let env = TempEnv::new("boot-repair");
    let expected_gid = test_owned_dir_gid();
    let alt_gid = alternate_member_gid(expected_gid);

    // 1. Fresh empty /owned PVC (no versions/ directory yet) is repaired cleanly on boot.
    fs::set_permissions(&env.owned, fs::Permissions::from_mode(0o755)).unwrap();
    if let Some(other) = alt_gid {
        chown(&env.owned, None, Some(other)).unwrap();
    }
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(expected_gid);

    stager.recover_pending_rotation().unwrap();
    assert_eq!(dir_mode(&env.owned), 0o2775);
    assert_eq!(dir_gid(&env.owned), expected_gid);

    // 2. Stage two releases (simulating an old stager writing v1 and v2 before restart),
    //    downgrade the full /owned tree to legacy 0755 (and foreign gid when available),
    //    then invoke ONLY the startup entry point (`recover_pending_rotation`) before any
    //    delivery arrives so the orchestrator's first PruneExcept succeeds.
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let emitter = OrderedEmitter::new(env.owned.clone());
    stager.stage_release(&v1, &source, &emitter).unwrap();
    stager.stage_release(&v2, &source, &emitter).unwrap();

    let v1_dir = env.owned.join("versions").join(&v1.version);
    let v2_dir = env.owned.join("versions").join(&v2.version);
    let owned_dirs = [
        env.owned.clone(),
        env.owned.join("versions"),
        env.owned.join("staged"),
        env.owned.join(".restart-requested"),
        v1_dir.clone(),
        v1_dir.join("bin"),
        v1_dir.join("abi"),
        v1_dir.join("lib"),
        v1_dir.join("web"),
        v1_dir.join("web/portal"),
        v2_dir.clone(),
        v2_dir.join("bin"),
        v2_dir.join("abi"),
        v2_dir.join("lib"),
        v2_dir.join("web"),
        v2_dir.join("web/portal"),
    ];
    for dir in &owned_dirs {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(other) = alt_gid {
            chown(dir, None, Some(other)).unwrap();
        }
    }

    stager.recover_pending_rotation().unwrap();

    for dir in &owned_dirs {
        assert_eq!(
            dir_mode(dir),
            0o2775,
            "startup recover_pending_rotation must repair 0o755 to 0o2775 on {}",
            dir.display()
        );
        assert_eq!(
            dir_gid(dir),
            expected_gid,
            "startup recover_pending_rotation must align gid to {expected_gid} on {}",
            dir.display()
        );
    }
    assert_eq!(dir_mode(&v1_dir.join("bin/forge-portal")), 0o755);
    assert_eq!(dir_mode(&v1_dir.join("abi/abi.json")), 0o644);
    assert_eq!(dir_mode(&v2_dir.join("bin/forge-portal")), 0o755);
    assert_eq!(dir_mode(&v2_dir.join("abi/abi.json")), 0o644);
}

#[test]
fn default_stager_attempts_real_chown_to_orchestrator_gid_10082() {
    assert_eq!(ORCHESTRATOR_OWNED_GID, 10082);

    let env = TempEnv::new("default-gid-10082");
    // Pre-set mode to 0o2775 so this test proves chown still executes even when mode matches.
    fs::set_permissions(&env.owned, fs::Permissions::from_mode(0o2775)).unwrap();
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let config = ServiceStagerConfig {
        role: "portal".into(),
        namespace: "mission-control".into(),
        deployment: "forge-portal".into(),
        owned_root: env.owned.clone(),
    };
    let default_stager = OwnedPvcStager::new(fs.clone(), config.clone());
    assert_eq!(
        default_stager.owned_dir_gid(),
        10082,
        "production default stager must target orchestrator GID 10082"
    );

    let (_, groups) = process_gids();
    let res = default_stager.recover_pending_rotation();
    if groups.contains(&10082) {
        res.expect("stager in supplemental group 10082 must align owned_root to gid 10082");
        assert_eq!(dir_mode(&env.owned), 0o2775);
        assert_eq!(dir_gid(&env.owned), 10082);
    } else {
        let err = res.expect_err(
            "default stager without supplementalGroups: [10082] must fail closed on chown EPERM",
        );
        assert!(
            matches!(err, K8sError::Io(_)),
            "expected K8sError::Io(EPERM), got {err:?}"
        );
    }

    // Explicitly prove EPERM is NEVER swallowed on either boot recovery or staging when
    // chown targets a GID outside the process's supplementary groups, and that failed
    // boot recovery does not mutate a legacy 0755 directory to 0o2775.
    let ungranted_gid = non_member_gid();
    let fail_env = TempEnv::new("chown-eperm-fail-closed");
    fs::set_permissions(&fail_env.owned, fs::Permissions::from_mode(0o755)).unwrap();
    let fail_stager = OwnedPvcStager::new(
        fs.clone(),
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: fail_env.owned.clone(),
        },
    )
    .with_owned_dir_gid(ungranted_gid);

    let boot_err = fail_stager
        .recover_pending_rotation()
        .expect_err("boot repair must propagate chown EPERM");
    assert!(matches!(boot_err, K8sError::Io(_)));
    assert_eq!(
        dir_mode(&fail_env.owned),
        0o755,
        "failed chown must not leave legacy 0755 dir half-mutated to 0o2775"
    );

    let v1 = fail_env.publish_release(1, 'a', b"\x7fELF-portal-v1");
    let source = GlobalPvcArtifactSource::new(fs, fail_env.global.clone());
    let emitter = OrderedEmitter::new(fail_env.owned.clone());
    let stage_err = fail_stager
        .stage_release(&v1, &source, &emitter)
        .expect_err("stage_release must propagate chown EPERM");
    assert!(matches!(stage_err, K8sError::Io(_)));
    assert!(
        emitter.emitted.lock().unwrap().is_empty(),
        "failed chown must abort staging before restart emission"
    );
}

#[test]
fn staging_preserves_empty_lib_and_other_empty_dirs_for_stage_owned_libraries() {
    use forge_clients::process::{
        boot::Config as ProcessConfig, EnvPolicy, ProcessOps, ProcessRequest, ProcessService,
        StdinPolicy, StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
    };

    let env = TempEnv::new("empty-dirs");
    let expected_gid = test_owned_dir_gid();

    // Publish a release for event-relay with zero shared libraries so releases/<v>/lib
    // is an empty directory, and add an extra empty directory to the source release tree.
    let seq = 5u64;
    let commit = "e".repeat(40);
    let version = format!("{seq:06}-{}", &commit[..8]);
    let src = env.root.join("src-empty-lib");
    fs::create_dir_all(&src).unwrap();
    let bin = src.join("forge-event-relay");
    fs::write(&bin, b"\x7fELF-event-relay-static").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let web_file = src.join("web.bin");
    fs::write(&web_file, b"web-static").unwrap();

    struct NoopAnnounce;
    impl ReleaseAnnouncement for NoopAnnounce {
        fn announce(&self, _: &ReleaseBundlePublished, _: &[u8]) -> Result<(), K8sError> {
            Ok(())
        }
    }
    let fs_svc = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let publisher = GlobalReleasePublisher::new(fs_svc.clone(), env.global.clone(), 1);
    let published = publisher
        .publish_pvc_bundle(
            &env.web,
            &PvcBundle {
                abi: AbiManifest {
                    schema_version: 1,
                    version: version.clone(),
                    promotion_seq: seq,
                    commit: commit.clone(),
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
                    shared_libraries: BTreeMap::new(),
                    coupled_roles: Vec::new(),
                },
                files: [
                    ("bin/forge-event-relay", bin),
                    ("web/portal/manifest.json", web_file.clone()),
                    ("web/portal/main.js", web_file.clone()),
                    ("web/portal/app.wasm", web_file.clone()),
                    ("web/portal/worker.js", web_file.clone()),
                    ("web/portal/style.css", web_file.clone()),
                    ("web/studio/manifest.json", web_file.clone()),
                    ("web/studio/studio.wasm", web_file.clone()),
                    ("web/studio/scout-playtest.wasm", web_file),
                ]
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .collect(),
                roles: BTreeMap::from([(
                    "event-relay".into(),
                    vec!["bin/forge-event-relay".into()],
                )]),
            },
            &NoopAnnounce,
        )
        .unwrap();

    // Add a second empty directory alongside empty lib/ in the published source tree.
    let global_release_dir = env.global.join("releases").join(&version);
    assert!(
        global_release_dir.join("lib").is_dir()
            && fs::read_dir(global_release_dir.join("lib"))
                .unwrap()
                .next()
                .is_none(),
        "publisher must leave releases/<v>/lib as an empty directory"
    );
    fs::create_dir_all(global_release_dir.join("share/empty-extra")).unwrap();
    let unselected = global_release_dir.join("share/other-role");
    fs::create_dir_all(&unselected).unwrap();
    fs::write(unselected.join("data"), b"outside the role slice").unwrap();

    let announcement = ReleaseReadyAnnouncement {
        schema_version: 1,
        event_id: format!("00000000-0000-4000-8000-{seq:012}"),
        kind: RELEASE_BUNDLE_KIND.into(),
        version: published.identity.version,
        promotion_seq: published.identity.promotion_seq,
        commit: published.identity.commit,
        abi_epoch: published.identity.abi_epoch,
        manifest_sha256: published.identity.manifest_sha256,
        roles: published.roles.into_keys().collect(),
    };

    let source = GlobalPvcArtifactSource::new(fs_svc.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs_svc,
        ServiceStagerConfig {
            role: "event-relay".into(),
            namespace: "cicd".into(),
            deployment: "forge-event-relay".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(expected_gid);

    struct StaticRoleEmitter;
    impl IoClient for StaticRoleEmitter {
        type Request = ServiceRestartRequest;
        type Response = RestartRequestReceipt;
        type Error = K8sError;
        fn execute(&self, req: ServiceRestartRequest) -> Result<RestartRequestReceipt, K8sError> {
            Ok(RestartRequestReceipt {
                event_id: format!("evt-{}", req.target_version),
                request_id: req.request_id(),
            })
        }
    }

    let outcome = stager
        .stage_release(&announcement, &source, &StaticRoleEmitter)
        .unwrap();
    assert!(matches!(
        outcome,
        StageOutcome::StagedAndRestartRequested { .. }
    ));

    let version_dir = env.owned.join("versions").join(&version);
    for empty_dir in [
        version_dir.join("lib"),
        version_dir.join("share/empty-extra"),
        version_dir.join("share/other-role"),
    ] {
        assert!(
            empty_dir.is_dir(),
            "expected preserved empty directory at {}",
            empty_dir.display()
        );
        assert!(
            fs::read_dir(&empty_dir).unwrap().next().is_none(),
            "expected {} to remain empty",
            empty_dir.display()
        );
        assert_eq!(dir_mode(&empty_dir), 0o2775);
        assert_eq!(dir_gid(&empty_dir), expected_gid);
    }

    // Verify the exact stage-owned-libraries initContainer contract from runtime.yaml
    // succeeds against the staged /owned/latest/lib tree.
    let runtime_yaml = include_str!(
        "../../../../../../resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml"
    );
    assert!(
        runtime_yaml.contains(
            r#"args: ["-a", "--no-preserve=ownership", "--", "/owned/latest/lib", "/opt/forge/runtime/lib"]"#
        ),
        "runtime.yaml stage-owned-libraries contract drifted"
    );
    let runtime_dest = env.root.join("runtime");
    fs::create_dir_all(&runtime_dest).unwrap();
    let process = ProcessService::from_io(SystemProcessClient::new(ProcessConfig::default()));
    let cp_out = process
        .execute(ProcessRequest {
            argv: vec![
                "/usr/bin/cp".into(),
                "-a".into(),
                "--no-preserve=ownership".into(),
                "--".into(),
                env.owned.join("latest/lib").display().to_string(),
                runtime_dest.join("lib").display().to_string(),
            ],
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: vec!["PATH".into()],
                set: BTreeMap::new(),
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(4096),
                max_stderr: Some(4096),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .unwrap();
    assert_eq!(
        cp_out.status.code(),
        Some(0),
        "stage-owned-libraries cp must succeed against staged latest/lib: stderr={}",
        String::from_utf8_lossy(&cp_out.stderr)
    );
    assert!(runtime_dest.join("lib").is_dir());

    fs::remove_dir(version_dir.join("lib")).unwrap();
    let outcome = stager
        .stage_release(&announcement, &source, &StaticRoleEmitter)
        .unwrap();
    assert!(matches!(
        outcome,
        StageOutcome::AlreadyActive {
            replayed_restart_request: false,
            ..
        }
    ));
    assert!(env.owned.join("latest/lib").is_dir());
}

#[test]
fn first_boot_priming_populates_empty_owned_tree_with_full_layout_and_second_boot_is_noop() {
    let env = TempEnv::new("first-boot-prime");
    let expected_uid = fs::metadata("/proc/self").expect("stat /proc/self").uid();
    let expected_gid = test_owned_dir_gid();

    // Start from an empty /owned directory with legacy 0755 permissions (simulating fresh PVC).
    fs::set_permissions(&env.owned, fs::Permissions::from_mode(0o755)).unwrap();
    let v1 = env.publish_release(1, 'a', b"\x7fELF-portal-v1");

    let fs_svc = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let source = GlobalPvcArtifactSource::new(fs_svc.clone(), env.global.clone());
    let stager = OwnedPvcStager::new(
        fs_svc.clone(),
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: env.owned.clone(),
        },
    )
    .with_owned_dir_gid(expected_gid);

    // First boot primes the full layout from global-release/latest.json.
    let first = stager
        .prime_first_boot(&source, Some(expected_uid))
        .unwrap();
    assert_eq!(
        first,
        PrimeOutcome::Primed {
            version: v1.version.clone()
        }
    );

    let v1_dir = env.owned.join("versions").join(&v1.version);
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("active.json")).unwrap(),
        PathBuf::from("latest/active.json")
    );
    let active_in_version: OwnedActiveMetadata =
        serde_json::from_slice(&fs::read(v1_dir.join("active.json")).unwrap()).unwrap();
    let active_via_root: OwnedActiveMetadata =
        serde_json::from_slice(&fs::read(env.owned.join("active.json")).unwrap()).unwrap();
    assert_eq!(active_in_version, active_via_root);
    assert_eq!(active_in_version.version, v1.version);
    assert_eq!(active_in_version.manifest_sha256, v1.manifest_sha256);

    for dir in [
        env.owned.clone(),
        env.owned.join("versions"),
        env.owned.join("staged"),
        v1_dir.clone(),
        v1_dir.join("bin"),
        v1_dir.join("abi"),
        v1_dir.join("lib"),
        v1_dir.join("web"),
        v1_dir.join("web/portal"),
    ] {
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert_eq!(
            meta.uid(),
            expected_uid,
            "uid mismatch on {}",
            dir.display()
        );
        assert_eq!(
            meta.gid(),
            expected_gid,
            "gid mismatch on {}",
            dir.display()
        );
        assert_eq!(dir_mode(&dir), 0o2775, "mode mismatch on {}", dir.display());
    }
    for file in [
        v1_dir.join("bin/forge-portal"),
        v1_dir.join("abi/abi.json"),
        v1_dir.join("manifest.json"),
        v1_dir.join("active.json"),
    ] {
        let meta = fs::symlink_metadata(&file).unwrap();
        assert_eq!(
            meta.uid(),
            expected_uid,
            "file uid mismatch on {}",
            file.display()
        );
        assert_eq!(
            meta.gid(),
            expected_gid,
            "file gid mismatch on {}",
            file.display()
        );
    }
    assert_eq!(dir_mode(&v1_dir.join("bin/forge-portal")), 0o755);

    // Publish a newer v2 release in global-release, then run a second boot:
    // priming MUST be a strict no-op (never overwrites an already-primed owned tree).
    let v2 = env.publish_release(2, 'b', b"\x7fELF-portal-v2");
    let before_second_boot = snapshot_tree(&env.owned);
    let second = stager
        .prime_first_boot(&source, Some(expected_uid))
        .unwrap();
    assert_eq!(
        second,
        PrimeOutcome::AlreadyPrimed {
            version: v1.version.clone()
        }
    );
    assert_eq!(snapshot_tree(&env.owned), before_second_boot);

    // Boot-time repair walk succeeds with zero EPERM, and normal stager upgrade v1 -> v2 works.
    stager.recover_pending_rotation().unwrap();
    let emitter = OrderedEmitter::new(env.owned.clone());
    let upgraded = stager.stage_release(&v2, &source, &emitter).unwrap();
    assert!(matches!(
        upgraded,
        StageOutcome::StagedAndRestartRequested {
            from_version: Some(ref prev),
            ref target_version,
            ..
        } if prev == &v1.version && target_version == &v2.version
    ));
    assert_eq!(
        fs::read_link(env.owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read_link(env.owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v1.version)
    );

    // Also verify priming when owned_root itself does not yet exist (absent dir).
    let absent_owned = env.root.join("absent-owned");
    assert!(!absent_owned.exists());
    let absent_stager = OwnedPvcStager::new(
        fs_svc,
        ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: absent_owned.clone(),
        },
    )
    .with_owned_dir_gid(expected_gid);
    let primed_absent = absent_stager
        .prime_first_boot(&source, Some(expected_uid))
        .unwrap();
    assert_eq!(
        primed_absent,
        PrimeOutcome::Primed {
            version: v2.version.clone()
        }
    );
    assert_eq!(dir_mode(&absent_owned), 0o2775);
    assert_eq!(
        fs::read_link(absent_owned.join("latest")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read_link(absent_owned.join("previous")).unwrap(),
        PathBuf::from("versions").join(&v2.version)
    );
    assert_eq!(
        fs::read_link(absent_owned.join("active.json")).unwrap(),
        PathBuf::from("latest/active.json")
    );
}

fn encode_base64_for_test(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let t = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((t >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((t >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((t >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(t & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}
