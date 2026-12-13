use std::process::Command;

fn doc_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-doc-tools"))
}

#[test]
fn forge_doc_tools_cli_help_and_argument_validation() {
    let help = doc_bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));

    assert!(!doc_bin().arg("unknown").output().unwrap().status.success());
    assert!(!doc_bin()
        .args(["mermaid-render", "--bad"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["mermaid-render", "--renderer"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args([
            "mermaid-render",
            "--root",
            "/nonexistent-mermaid-dir",
            "--check"
        ])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .arg("export-captures")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["export-captures", "/tmp/none", "--bad"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["wireframes", "--bad"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .arg("proposal-pdf")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["proposal-pdf", "unknown"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["proposal-pdf", "forge-ide-ui", "--bad"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .arg("k3s-capture")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["k3s-capture", "--kubeconfig", "/tmp/k.yaml"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["k3s-capture", "--kubeconfig"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args(["k3s-capture", "--output", "/tmp/out.json"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args([
            "k3s-capture",
            "--kubeconfig",
            "/tmp/k.yaml",
            "--output",
            "/tmp/out.json",
            "--bad",
        ])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!doc_bin()
        .args([
            "k3s-capture",
            "--kubeconfig",
            "/tmp/same.yaml",
            "--output",
            "/tmp/same.yaml",
        ])
        .output()
        .unwrap()
        .status
        .success());
}
