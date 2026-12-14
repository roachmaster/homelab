//! Q17 Slice 4 behavioral tests for `forge_doc_tools::design_forge::SystemFsClient` (default features).

use forge_core::io_client::IoClient;
use forge_doc_tools::design_forge::{FsError, FsRequest, FsResponse, SystemFsClient};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[test]
fn system_fs_client_executes_all_request_variants_and_reports_errors() {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("q17-df-fs-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let fs = SystemFsClient;

    // Exists(false) -> CreateDirAll -> Exists(true)
    assert_eq!(
        fs.execute(FsRequest::Exists(root.clone())).unwrap(),
        FsResponse::Bool(false)
    );
    assert_eq!(
        fs.execute(FsRequest::CreateDirAll(root.clone())).unwrap(),
        FsResponse::Unit
    );
    assert_eq!(
        fs.execute(FsRequest::Exists(root.clone())).unwrap(),
        FsResponse::Bool(true)
    );

    // WriteText creates missing parent directories and writes UTF-8 text
    let nested = root.join("cards/b.json");
    assert_eq!(
        fs.execute(FsRequest::WriteText {
            path: nested.clone(),
            content: "hello".into(),
        })
        .unwrap(),
        FsResponse::Unit
    );
    assert_eq!(
        fs.execute(FsRequest::ReadText(nested.clone())).unwrap(),
        FsResponse::Text("hello".into())
    );

    // AppendText creates missing parents and appends sequentially
    let log = root.join("logs/llm.jsonl");
    assert_eq!(
        fs.execute(FsRequest::AppendText {
            path: log.clone(),
            content: "line1\n".into(),
        })
        .unwrap(),
        FsResponse::Unit
    );
    assert_eq!(
        fs.execute(FsRequest::AppendText {
            path: log.clone(),
            content: "line2\n".into(),
        })
        .unwrap(),
        FsResponse::Unit
    );
    assert_eq!(
        fs.execute(FsRequest::ReadText(log)).unwrap(),
        FsResponse::Text("line1\nline2\n".into())
    );

    // ListDir returns sorted filenames
    fs.execute(FsRequest::WriteText {
        path: root.join("cards/a.json"),
        content: "{}".into(),
    })
    .unwrap();
    assert_eq!(
        fs.execute(FsRequest::ListDir(root.join("cards"))).unwrap(),
        FsResponse::Entries(vec!["a.json".into(), "b.json".into()])
    );

    // Error paths & FsError Display
    let missing_dir = fs.execute(FsRequest::ListDir(root.join("no-such-dir"))).unwrap_err();
    assert!(missing_dir.to_string().contains("read_dir"));
    let missing_file = fs.execute(FsRequest::ReadText(root.join("missing.txt"))).unwrap_err();
    assert!(missing_file.to_string().contains("read "));
    let write_on_dir = fs
        .execute(FsRequest::WriteText {
            path: root.join("cards"),
            content: "x".into(),
        })
        .unwrap_err();
    assert!(write_on_dir.to_string().contains("write "));
    let append_on_dir = fs
        .execute(FsRequest::AppendText {
            path: root.join("cards"),
            content: "x".into(),
        })
        .unwrap_err();
    assert!(append_on_dir.to_string().contains("open "));
    let err_display: &dyn std::error::Error = &FsError("custom".into());
    assert_eq!(err_display.to_string(), "custom");

    let _ = std::fs::remove_dir_all(&root);
}
