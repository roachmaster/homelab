//! Offline integration coverage for `forge-doc-tools` CLI, `SystemDocFs`, `validate_svg_bytes`,
//! `parse_png_dimensions`, and offline wireframe/proposal-pdf generation.

use forge_core::io_client::IoClient;
use forge_doc_tools::{
    parse_png_dimensions, sha256_hex, validate_svg_bytes, DocFsRequest, DocFsResponse, SystemDocFs,
};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn doc_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-doc-tools"));
    cmd.stdin(Stdio::null());
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn doc_tools_cli_wireframes_proposal_pdf_and_error_paths_run_offline() {
    let tmp = temp_dir("forge-doc-cli");
    std::fs::create_dir_all(&tmp).unwrap();

    // --help exits 0
    let help = doc_cmd().arg("--help").output().unwrap();
    assert!(help.status.success());

    // wireframes --svg-only into temp dir
    let wf_dir = tmp.join("wf");
    let wf = doc_cmd()
        .args([
            "wireframes",
            "--output-dir",
            wf_dir.to_str().unwrap(),
            "--svg-only",
        ])
        .output()
        .unwrap();
    assert!(wf.status.success());
    assert!(wf_dir.exists());

    // proposal-pdf --no-inkscape into temp dir using actual repo root
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap()
        .to_path_buf();
    let pdf_out = tmp.join("proposal.pdf");
    let pdf = doc_cmd()
        .args([
            "proposal-pdf",
            "forge-ide-ui",
            "--output",
            pdf_out.to_str().unwrap(),
            "--repo-root",
            repo_root.to_str().unwrap(),
            "--no-inkscape",
        ])
        .output()
        .unwrap();
    assert!(pdf.status.success());
    assert!(pdf_out.exists());

    // Error CLI flag combinations (fast fail)
    for args in [
        vec!["unknown-subcmd"],
        vec!["mermaid-render", "--bad-flag"],
        vec!["mermaid-render", "--renderer"],
        vec!["mermaid-render", "--png-dir"],
        vec!["mermaid-render", "--root"],
        vec!["export-captures"],
        vec![
            "export-captures",
            tmp.join("missing").to_str().unwrap(),
            "--bad",
        ],
        vec!["wireframes", "--bad-flag"],
        vec!["wireframes", "--output-dir"],
        vec!["proposal-pdf"],
        vec!["proposal-pdf", "unknown-kind"],
        vec!["proposal-pdf", "remote-ide", "--output"],
        vec!["proposal-pdf", "remote-ide", "--bad"],
        vec!["k3s-capture"],
        vec!["k3s-capture", "--kubeconfig"],
        vec!["k3s-capture", "--output"],
        vec![
            "k3s-capture",
            "--kubeconfig=/tmp/same",
            "--output=/tmp/same",
        ],
        vec!["k3s-capture", "--bad"],
    ] {
        let out = doc_cmd().args(&args).output().unwrap();
        assert!(!out.status.success());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn doc_tools_system_fs_svg_validator_and_png_parser_cover_edges() {
    let fs = SystemDocFs;
    let resp_path = fs
        .execute(DocFsRequest::CreateTempDir {
            prefix: "doc-fs-test-".into(),
        })
        .unwrap();
    let DocFsResponse::Path(dir) = resp_path else {
        panic!("expected Path");
    };
    let f1 = dir.join("sub/a.txt");
    let f2 = dir.join("b.txt");
    fs.execute(DocFsRequest::WriteBytes {
        path: f1.clone(),
        bytes: b"hello".to_vec(),
    })
    .unwrap();
    fs.execute(DocFsRequest::CopyFile {
        from: f1.clone(),
        to: f2.clone(),
    })
    .unwrap();
    assert_eq!(
        fs.execute(DocFsRequest::IsFile(f2.clone())).unwrap(),
        DocFsResponse::Bool(true)
    );
    assert_eq!(
        fs.execute(DocFsRequest::IsSymlink(f2.clone())).unwrap(),
        DocFsResponse::Bool(false)
    );
    assert_eq!(
        fs.execute(DocFsRequest::ReadBytes(f2)).unwrap(),
        DocFsResponse::Bytes(b"hello".to_vec())
    );
    fs.execute(DocFsRequest::RemoveDirAll(dir)).unwrap();

    // SVG safety checks
    assert!(validate_svg_bytes(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", "ok.svg").is_ok());
    assert!(validate_svg_bytes(b"\xff\xfe", "bad_utf8.svg").is_err());
    assert!(validate_svg_bytes(b"<svg><text>file:///etc/passwd</text></svg>", "file.svg").is_err());
    assert!(validate_svg_bytes(b"<html/>", "html.svg").is_err());
    assert!(validate_svg_bytes(b"<svg><script>alert(1)</script></svg>", "js.svg").is_err());
    assert!(validate_svg_bytes(b"<svg><foreignObject/></svg>", "fo.svg").is_err());
    assert!(validate_svg_bytes(b"<svg onclick=\"x()\"/>", "on.svg").is_err());
    assert!(
        validate_svg_bytes(b"<svg><a href=\"https://evil.example\"/></svg>", "href.svg").is_err()
    );

    // PNG parser
    let mut png = Vec::from(*b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR");
    png.extend_from_slice(&320u32.to_be_bytes());
    png.extend_from_slice(&240u32.to_be_bytes());
    assert_eq!(parse_png_dimensions(&png).unwrap(), (320, 240));
    assert!(parse_png_dimensions(b"not-a-png").is_err());
    assert_eq!(sha256_hex(b"").len(), 64);
}
