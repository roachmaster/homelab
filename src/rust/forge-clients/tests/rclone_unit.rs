use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::rclone::*;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_rclone_argv_for_copy_sync_ls_size_and_check() {
    let mem = MemoryProcessClient::new();
    for _ in 0..5 {
        mem.push_exit(0, b"128 item.bin\n", b"");
    }
    let client = RcloneClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(60));

    let common = RcloneCommonOptions {
        config_path: Some(PathBuf::from("/etc/rclone/rclone.conf")),
        drive_root_folder_id: Some("1AbCdEfG".into()),
        dry_run: true,
        extra_args: vec!["--transfers".into(), "4".into()],
    };
    let transfer = RcloneTransferOptions {
        source: RcloneLocation::Local(PathBuf::from("/tmp/bundle")),
        destination: RcloneLocation::remote("gdrive", "snapshots/2026"),
        common: common.clone(),
    };
    let target = RcloneTargetOptions {
        target: RcloneLocation::remote("gdrive", "snapshots"),
        common,
    };

    client.copy(&transfer, timeout).unwrap();
    client.sync(&transfer, timeout).unwrap();
    let ls_out = client.ls(&target, timeout).unwrap();
    assert_eq!(ls_out.stdout, "128 item.bin\n");
    client.size(&target, timeout).unwrap();
    client.check(&transfer, timeout).unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 5);
    assert_eq!(
        reqs[0].argv,
        vec![
            "rclone",
            "copy",
            "--config",
            "/etc/rclone/rclone.conf",
            "--drive-root-folder-id",
            "1AbCdEfG",
            "--dry-run",
            "/tmp/bundle",
            "gdrive:snapshots/2026",
            "--transfers",
            "4",
        ]
    );
    assert_eq!(reqs[1].argv[1], "sync");
    assert_eq!(
        reqs[2].argv,
        vec![
            "rclone",
            "ls",
            "--config",
            "/etc/rclone/rclone.conf",
            "--drive-root-folder-id",
            "1AbCdEfG",
            "--dry-run",
            "gdrive:snapshots",
            "--transfers",
            "4",
        ]
    );
    assert_eq!(reqs[3].argv[1], "size");
    assert_eq!(reqs[4].argv[1], "check");
}

#[test]
fn rejects_empty_remote_name_or_colon_in_remote_name_purely() {
    let mem = MemoryProcessClient::new();
    let client = RcloneClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    let bad_remote = RcloneTargetOptions {
        target: RcloneLocation::remote("gdrive:bad", "folder"),
        common: RcloneCommonOptions::default(),
    };
    assert!(matches!(
        client.ls(&bad_remote, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
