//! Register-freeze-create-execute conformance tests for `forge-host::boot`.

use super::super::*;
use crate::boot::memory::{assemble_in_memory, sample_config, MemorySeed};
use forge_core::provider::InstanceProvider;
use std::path::PathBuf;

// Conformance Test 4: full 6-group cross-crate Registry::freeze() + execution over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let cfg = sample_config("leonardo");
    let host = assemble_in_memory(cfg, MemorySeed::default()).unwrap();
    assert_eq!(host.frozen_group_count, 6);
    assert!(host
        .work_catalog
        .acquire()
        .unwrap()
        .project("homelab")
        .is_some());
    assert_eq!(host.coding_worker_plan.daemon, DaemonKind::CodingWorker);
    assert_eq!(host.runner_plan.daemon, DaemonKind::Runner);
    assert_eq!(
        host.publication_worker_plan.daemon,
        DaemonKind::PublicationWorker
    );
    assert_eq!(
        host.external_delivery_plan.daemon,
        DaemonKind::ExternalDelivery
    );
    assert_eq!(host.gpu_worker_plan.daemon, DaemonKind::GpuWorker);
}

struct BootDirectories(PathBuf);

impl BootDirectories {
    fn create() -> Self {
        use std::os::unix::fs::DirBuilderExt;

        let folder = std::env::temp_dir().join(format!("forge-host-boot-{}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .unwrap();
        for name in ["work", "usage", "publication", "proofs"] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(folder.join(name))
                .unwrap();
        }
        Self(folder)
    }

    fn config(&self) -> Config {
        let mut config = sample_config("fixture-owner");
        config.worker.workspace_root = self.0.join("work");
        config.usage.metadata_root = self.0.join("usage");
        config.publication.state_root = self.0.join("publication");
        config.postgres.proof_root = self.0.join("proofs");
        let socket = self.0.join("unavailable-database");
        config.postgres.worker.host = socket.display().to_string();
        config.postgres.reconciler.host = socket.display().to_string();
        config
    }
}

impl Drop for BootDirectories {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn normal_daemon_assemblies_freeze_and_select_owned_providers() {
    use forge_core::io_client::IoClient;
    use forge_usage::boot::{UsageFsRequest, UsageFsResponse};

    let dirs = BootDirectories::create();
    let config = dirs.config();
    let usage = config.usage.metadata_root.join("probe");
    std::fs::write(&usage, b"usage fixture").unwrap();

    let worker = assemble_coding_worker(config.clone()).unwrap();
    assert_eq!(worker.plan.daemon, DaemonKind::CodingWorker);
    let fs = worker.workspace_fs.acquire().unwrap();
    assert_eq!(fs.root(), config.worker.workspace_root);
    assert!(std::ptr::eq(fs, worker.workspace_fs.acquire().unwrap()));

    let runner = assemble_runner(config.clone()).unwrap();
    assert_eq!(runner.plan.daemon, DaemonKind::Runner);
    assert!(runner
        .work_catalog
        .acquire()
        .unwrap()
        .project("homelab")
        .is_some());
    assert_eq!(
        runner
            .usage_fs
            .acquire()
            .unwrap()
            .execute(UsageFsRequest::ReadBytes(usage))
            .unwrap(),
        UsageFsResponse::Bytes(b"usage fixture".to_vec())
    );

    let publisher = assemble_publication_worker(config.clone()).unwrap();
    assert_eq!(publisher.plan.daemon, DaemonKind::PublicationWorker);
    let executor = publisher.process_exec.acquire().unwrap();
    assert!(std::ptr::eq(
        executor,
        publisher.process_exec.acquire().unwrap()
    ));
    assert!(publisher.ast_port.acquire().is_ok());

    let delivery = assemble_external_delivery(config.clone()).unwrap();
    assert_eq!(delivery.plan.daemon, DaemonKind::ExternalDelivery);
    let fs = delivery.publication_fs.acquire().unwrap();
    assert!(std::ptr::eq(fs, delivery.publication_fs.acquire().unwrap()));

    let gpu = assemble_gpu_worker(config.clone()).unwrap();
    assert_eq!(gpu.plan.daemon, DaemonKind::GpuWorker);
    assert_eq!(
        gpu.workspace_fs.acquire().unwrap().root(),
        config.worker.workspace_root
    );
    assert!(!dirs.0.join("unavailable-database").exists());
}
