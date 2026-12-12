use super::*;
use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_clients::fs::{FsOps, FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

const MANIFEST: &str = r#"{"schemaVersion":2,"layers":[]}"#;
const IMAGE: &str = "localhost/forge-fixture:v1";
const ARCHIVE: &str = "/images/archive.tar";
const STAGE: &str = "/images/forge-image-1";
const STAGED: &str = "/images/forge-image-1/base.oci.tar";

struct K3s(Mutex<VecDeque<(K3sRequest, K3sResponse)>>);

impl K3s {
    fn new(steps: Vec<(K3sRequest, K3sResponse)>) -> Self {
        Self(Mutex::new(steps.into()))
    }

    fn drained(self) {
        assert!(
            self.0.into_inner().unwrap().is_empty(),
            "missing cluster operations"
        );
    }
}

impl IoClient for K3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, actual: Self::Request) -> Result<Self::Response, Self::Error> {
        let (expected, response) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected cluster operation");
        assert_eq!(actual, expected);
        Ok(response)
    }
}

fn base() -> String {
    "docker.io/library/rust:1.97.1-bookworm".to_string()
}

fn digest() -> String {
    format!("sha256:{:x}", Sha256::digest(MANIFEST))
}

fn input(digest: Option<&str>) -> (MemoryFsClient, FsService, BuildInput) {
    let input = BuildInput {
        file: "/base.yaml".into(),
        archive: ARCHIVE.into(),
    };
    let image = format!(
        "baseImage:\n  from: {}\n  name: {IMAGE}\n  workdir: /workspace\n",
        base()
    );
    let file = match digest {
        Some(value) => format!("{image}  digest: {value}\n"),
        None => image,
    };
    let mem = MemoryFsClient::new();
    mem.seed_file(input.file.clone(), file.into_bytes());
    (mem.clone(), FsService::from_io(mem), input)
}

fn ok(text: &str) -> K3sResponse {
    K3sResponse {
        exit_code: 0,
        stdout: text.as_bytes().into(),
        stderr: String::new(),
    }
}

fn failed(message: &str) -> K3sResponse {
    K3sResponse {
        exit_code: 1,
        stdout: Vec::new(),
        stderr: message.into(),
    }
}

fn read(archive: &str, entry: &str) -> K3sRequest {
    K3sRequest::ReadOciEntry {
        archive: archive.into(),
        entry: entry.into(),
    }
}

fn read_manifest(archive: &str) -> K3sRequest {
    read(
        archive,
        &format!("blobs/sha256/{}", digest().trim_start_matches("sha256:")),
    )
}

fn index(image: &str) -> String {
    json!({"manifests":[{"digest":digest(),
        "annotations":{"org.opencontainers.image.ref.name":image}}]})
    .to_string()
}

fn inspection(archive: &str) -> Vec<(K3sRequest, K3sResponse)> {
    vec![
        (read(archive, "index.json"), ok(&index(IMAGE))),
        (read_manifest(archive), ok(MANIFEST)),
    ]
}

fn import_request(archive: &str) -> K3sRequest {
    K3sRequest::ImportOciArchive {
        archive: archive.into(),
    }
}

fn reference() -> String {
    format!("localhost/forge-fixture@{}", digest())
}

fn listed(name: &str, digest: &str) -> K3sResponse {
    ok(&format!(
        "REF TYPE DIGEST\n{name} application/vnd.oci.image.manifest.v1+json {digest}\n"
    ))
}

fn build_request() -> K3sRequest {
    K3sRequest::BuildBaseImage {
        from: base(),
        image: IMAGE.into(),
        workdir: "/workspace".into(),
        stage: STAGE.into(),
    }
}

fn export_request() -> K3sRequest {
    K3sRequest::ExportBaseImage {
        image: IMAGE.into(),
        stage: STAGE.into(),
    }
}

fn publish_request() -> K3sRequest {
    K3sRequest::PublishOciArchive {
        from: STAGED.into(),
        to: ARCHIVE.into(),
    }
}

#[test]
fn build_verifies_before_atomic_publication_and_confirms_the_runtime_digest() {
    let expected = digest();
    let (mem, fs, input) = input(None);
    mem.seed_file(format!("{STAGE}/digest"), expected.as_bytes());
    let mut steps = vec![(build_request(), ok("")), (export_request(), ok(""))];
    steps.extend(inspection(STAGED));
    steps.extend([
        (publish_request(), ok("")),
        (import_request(STAGED), ok("")),
        (K3sRequest::ListLocalOciImages, listed(&expected, &expected)),
        (
            K3sRequest::PinLocalOciImage {
                source: expected.clone(),
                reference: reference(),
            },
            ok(""),
        ),
        (
            K3sRequest::ListLocalOciImages,
            listed(&reference(), &expected),
        ),
    ]);
    let k3s = K3s::new(steps);
    let report = build(&fs, &k3s, input).unwrap();
    assert_eq!(report.image, IMAGE);
    assert_eq!(report.archive, Some(PathBuf::from(ARCHIVE)));
    assert_eq!(report.digest, Some(expected));
    assert!(report
        .containerfile
        .starts_with(&format!("FROM {}\n", base())));
    for install in [
        "wasm32-unknown-unknown",
        "rustfmt",
        "bubblewrap",
        "nats-server",
        "binutils",
        "postgresql-16",
        "bookworm-pgdg",
        "postgresql-archive-keyring.gpg",
    ] {
        assert!(
            report.containerfile.contains(install),
            "rendered Containerfile missing {install}"
        );
    }
    assert!(!fs.exists(STAGE.into()).unwrap());
    k3s.drained();
}

#[test]
fn build_reuses_existing_reviewed_archive_and_never_overwrites_it() {
    let expected = digest();
    let (mem, fs, input) = input(None);
    mem.seed_file(ARCHIVE, b"existing archive");
    let mut steps = inspection(ARCHIVE);
    steps.extend([
        (import_request(ARCHIVE), ok("")),
        (
            K3sRequest::ListLocalOciImages,
            listed(&reference(), &expected),
        ),
    ]);
    let k3s = K3s::new(steps);
    let report = build(&fs, &k3s, input).unwrap();
    assert_eq!(report.digest, Some(expected));
    assert_eq!(fs.read_bytes(ARCHIVE.into()).unwrap(), b"existing archive");
    k3s.drained();
}

#[test]
fn build_removes_staging_after_export_digest_or_publication_failure() {
    let expected = digest();
    let cases = [
        (
            vec![
                (build_request(), ok("")),
                (export_request(), failed("export failed")),
            ],
            expected.clone(),
            "export OCI archive",
        ),
        (
            {
                let mut steps = vec![(build_request(), ok("")), (export_request(), ok(""))];
                steps.extend(inspection(STAGED));
                steps
            },
            format!("sha256:{}", "b".repeat(64)),
            "differs from the build digest",
        ),
        (
            {
                let mut steps = vec![(build_request(), ok("")), (export_request(), ok(""))];
                steps.extend(inspection(STAGED));
                steps.push((publish_request(), failed("archive appeared concurrently")));
                steps
            },
            expected.clone(),
            "publish OCI archive",
        ),
    ];
    for (steps, observed, message) in cases {
        let (mem, fs, input) = input(None);
        mem.seed_file(format!("{STAGE}/digest"), observed.as_bytes());
        let k3s = K3s::new(steps);
        assert!(build(&fs, &k3s, input)
            .unwrap_err()
            .to_string()
            .contains(message));
        assert!(!fs.exists(STAGE.into()).unwrap());
        assert!(!fs.exists(ARCHIVE.into()).unwrap());
        k3s.drained();
    }
}

#[test]
fn import_rejects_archive_mismatch_before_loading_it_into_the_runtime() {
    let expected = digest();
    for (inspection, message) in [
        (
            vec![(read(ARCHIVE, "index.json"), ok("broken JSON"))],
            "invalid OCI archive index",
        ),
        (
            vec![(read(ARCHIVE, "index.json"), ok(r#"{"manifests":[]}"#))],
            "single OCI image",
        ),
        (
            vec![(
                read(ARCHIVE, "index.json"),
                ok(&index("localhost/other:v1")),
            )],
            "name or manifest digest differs",
        ),
        (
            vec![
                (read(ARCHIVE, "index.json"), ok(&index(IMAGE))),
                (read_manifest(ARCHIVE), ok("different bytes")),
            ],
            "manifest checksum",
        ),
        (
            vec![(read(ARCHIVE, "index.json"), failed("entry unavailable"))],
            "inspect OCI archive",
        ),
    ] {
        let (_, fs, input) = input(None);
        let k3s = K3s::new(inspection);
        assert!(import(&fs, &k3s, input)
            .unwrap_err()
            .to_string()
            .contains(message));
        k3s.drained();
    }
}

#[test]
fn import_reports_conflicting_or_unconfirmed_runtime_content() {
    let expected = digest();
    let wrong = format!("sha256:{}", "b".repeat(64));
    for (runtime, message) in [
        (
            vec![(import_request(ARCHIVE), failed("could not load archive"))],
            "import OCI archive into K3s",
        ),
        (
            vec![
                (import_request(ARCHIVE), ok("")),
                (K3sRequest::ListLocalOciImages, listed(&reference(), &wrong)),
            ],
            "points at different content",
        ),
        (
            vec![
                (import_request(ARCHIVE), ok("")),
                (K3sRequest::ListLocalOciImages, listed(IMAGE, &wrong)),
            ],
            "did not report the expected OCI manifest digest",
        ),
        (
            vec![
                (import_request(ARCHIVE), ok("")),
                (K3sRequest::ListLocalOciImages, listed(IMAGE, &expected)),
                (
                    K3sRequest::PinLocalOciImage {
                        source: IMAGE.into(),
                        reference: reference(),
                    },
                    ok(""),
                ),
                (K3sRequest::ListLocalOciImages, listed(IMAGE, &expected)),
            ],
            "register digest-pinned OCI image",
        ),
    ] {
        let (_, fs, input) = input(None);
        let mut steps = inspection(ARCHIVE);
        steps.extend(runtime);
        let k3s = K3s::new(steps);
        assert!(import(&fs, &k3s, input)
            .unwrap_err()
            .to_string()
            .contains(message));
        k3s.drained();
    }
}

#[test]
fn forge_base_ref_validator_accepts_latest_and_versioned_tags_and_rejects_digests() {
    assert!(is_valid_forge_base_ref(
        "localhost/forge-base:rust-1.97.1-bookworm-v2"
    ));
    assert!(is_valid_forge_base_ref("localhost/forge-base:latest"));
    let full_digest = format!("localhost/forge-base@sha256:{}", "9".repeat(64));
    let tagged_digest = format!("localhost/forge-base:latest@sha256:{}", "9".repeat(64));
    for bad in [
        "",
        "localhost/forge-base:",
        "localhost/forge-base:-bad",
        "localhost/forge-base@sha256:fixture",
        full_digest.as_str(),
        tagged_digest.as_str(),
        "localhost/other:rust-1.97.1-bookworm-v2",
        "localhost/other:latest",
        "docker.io/library/rust:1.97.1-bookworm",
        "docker.io/library/rust:latest",
    ] {
        assert!(!is_valid_forge_base_ref(bad), "unexpectedly accepted {bad}");
    }

    let source = "docker.io/library/rust:1.97.1-bookworm";
    assert!(validate_image(source, "localhost/forge-base:latest", "/workspace").is_ok());
    assert!(validate_image(
        source,
        "localhost/forge-base:rust-1.97.1-bookworm-v2",
        "/workspace"
    )
    .is_ok());
    assert!(validate_image(
        "docker.io/library/rust:latest",
        "localhost/forge-base:latest",
        "/workspace"
    )
    .is_err());
    assert!(validate_image(source, "localhost/other:latest", "/workspace").is_err());
    assert!(validate_image(
        "docker.io/library/postgres:latest",
        "localhost/forge-base:latest",
        "/workspace"
    )
    .is_err());
    assert!(validate_image(source, &tagged_digest, "/workspace").is_err());
    assert!(validate_image(source, &full_digest, "/workspace").is_err());
}
