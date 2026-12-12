//! Plan, build, and import a pinned base image as a local OCI archive.

use std::path::{Path, PathBuf};

use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::K8sError;
use crate::mcp_release::{invalid, small_file};
use crate::port::{K3sRequest, K3sResponse};
use crate::validation::{validate_no_parent_traversal, validate_safe_token};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildInput {
    pub file: PathBuf,
    pub archive: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub image: String,
    pub base: String,
    pub containerfile: String,
    pub archive: Option<PathBuf>,
    pub digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Values {
    base_image: Image,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    from: String,
    name: String,
    workdir: String,
}

pub(crate) fn sha256_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn base_tag_component(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

/// Accept a tag on `localhost/forge-base`, including the canonical `latest` tag.
/// Digest-pinned references are rejected.
pub fn is_valid_forge_base_ref(image: &str) -> bool {
    if let Some(tag) = image.strip_prefix("localhost/forge-base:") {
        return base_tag_component(tag);
    }
    false
}

fn image_component(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(&byte)
        })
}

pub(crate) fn validate_image(base: &str, image: &str, workdir: &str) -> Result<(), K8sError> {
    let source_tagged = base.rsplit_once(':').is_some_and(|(repo, tag)| {
        !repo.contains('@')
            && repo.split('/').count() >= 2
            && repo.split('/').all(image_component)
            && image_component(tag)
            && tag != "latest"
    });
    let local_tag = image
        .strip_prefix("localhost/")
        .and_then(|name| name.split_once(':'))
        .is_some_and(|(repo, tag)| {
            image_component(repo)
                && image_component(tag)
                && (tag != "latest" || repo == "forge-base")
        });
    let absolute_workdir = workdir
        .strip_prefix('/')
        .is_some_and(|path| path.split('/').all(image_component));
    if !source_tagged || !local_tag || !absolute_workdir {
        return Err(invalid(
            "base image requires a tagged source, a localhost destination tag and an absolute workdir",
        ));
    }
    Ok(())
}

const PGDG_KEY_URL: &str = "https://www.postgresql.org/media/keys/ACCC4CF8.asc";
const PGDG_KEY_SHA256: &str = "0144068502a1eddd2a0280ede10ef607d1ec592ce819940991203941564e8e76";

pub(crate) fn containerfile(base: &str, image: &str, workdir: &str) -> Result<String, K8sError> {
    validate_image(base, image, workdir)?;
    // The rust image's default toolchain is the pinned one. wasm32 and rustfmt
    // are added to that toolchain; PGDG (key ACCC4CF8, fingerprint
    // B97B 0AFC AA1A 47F0 44F2 44A0 7FCC 7D46 ACCC 4CF8) supplies
    // postgresql-16 on Debian bookworm alongside the release publisher's host
    // tools.
    Ok(format!(
        "\
FROM {base}
LABEL org.opencontainers.image.title=\"Forge base\"
ARG DEBIAN_FRONTEND=noninteractive
WORKDIR /tmp
RUN [\"curl\", \"-fsSL\", \"-o\", \"pgdg-ACCC4CF8.asc\", \"{PGDG_KEY_URL}\"]
RUN [\"perl\", \"-e\", \"open my $f, '>', shift @ARGV or die $!; print $f map {{ $_ . chr(10) }} @ARGV or die $!; close $f or die $!\", \"pgdg-ACCC4CF8.asc.sha256sum\", \"{PGDG_KEY_SHA256}  pgdg-ACCC4CF8.asc\"]
RUN [\"sha256sum\", \"-c\", \"pgdg-ACCC4CF8.asc.sha256sum\"]
RUN [\"install\", \"-d\", \"-m\", \"0755\", \"/usr/share/keyrings\"]
RUN [\"gpg\", \"--batch\", \"--yes\", \"--dearmor\", \"--output\", \"/usr/share/keyrings/postgresql-archive-keyring.gpg\", \"pgdg-ACCC4CF8.asc\"]
RUN [\"chmod\", \"0644\", \"/usr/share/keyrings/postgresql-archive-keyring.gpg\"]
RUN [\"rm\", \"-f\", \"pgdg-ACCC4CF8.asc\", \"pgdg-ACCC4CF8.asc.sha256sum\"]
RUN [\"perl\", \"-e\", \"open my $f, '>', shift @ARGV or die $!; print $f map {{ $_ . chr(10) }} @ARGV or die $!; close $f or die $!\", \"/etc/apt/sources.list.d/pgdg.sources\", \"Types: deb\", \"URIs: https://apt.postgresql.org/pub/repos/apt\", \"Suites: bookworm-pgdg\", \"Components: main\", \"Signed-By: /usr/share/keyrings/postgresql-archive-keyring.gpg\"]
RUN [\"chmod\", \"0644\", \"/etc/apt/sources.list.d/pgdg.sources\"]
RUN [\"install\", \"-d\", \"-m\", \"0755\", \"/etc/postgresql-common/createcluster.d\"]
RUN [\"perl\", \"-e\", \"open my $f, '>', shift @ARGV or die $!; print $f map {{ $_ . chr(10) }} @ARGV or die $!; close $f or die $!\", \"/etc/postgresql-common/createcluster.d/no-main-cluster.conf\", \"create_main_cluster = false\"]
RUN [\"chmod\", \"0644\", \"/etc/postgresql-common/createcluster.d/no-main-cluster.conf\"]
WORKDIR {workdir}
RUN [\"apt-get\", \"update\"]
RUN [\"apt-get\", \"install\", \"-y\", \"--no-install-recommends\", \"nodejs\", \"nftables\", \"binutils\", \"bubblewrap\", \"nats-server\", \"postgresql-16\"]
RUN [\"apt-get\", \"clean\"]
RUN [\"rustup\", \"target\", \"add\", \"wasm32-unknown-unknown\"]
RUN [\"rustup\", \"component\", \"add\", \"rustfmt\"]
WORKDIR /tmp
RUN [\"curl\", \"-fsSL\", \"-o\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"https://get.helm.sh/helm-v4.3.2-linux-amd64.tar.gz\"]
RUN [\"curl\", \"-fsSL\", \"-o\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\", \"https://get.helm.sh/helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
RUN [\"sha256sum\", \"-c\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
RUN [\"tar\", \"-xzf\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"-C\", \"/usr/local/bin\", \"--strip-components=1\", \"linux-amd64/helm\"]
RUN [\"rm\", \"-f\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
WORKDIR {workdir}
"
    ))
}

pub(crate) fn archive_path(path: &Path) -> Result<(), K8sError> {
    validate_no_parent_traversal("OCI archive", path)?;
    let Some(text) = path.to_str() else {
        return Err(invalid("OCI archive path must be UTF-8"));
    };
    if !path.is_absolute()
        || path.extension().and_then(|s| s.to_str()) != Some("tar")
        || text.contains(':')
    {
        return Err(invalid("OCI archive must be an absolute .tar path"));
    }
    validate_safe_token("OCI archive", text)
}

fn load(fs: &dyn FsOps, path: &Path) -> Result<Image, K8sError> {
    let values: Values = serde_yaml_ng::from_slice(&small_file(fs, path, 16 * 1024)?)
        .map_err(|_| invalid("invalid baseImage declaration"))?;
    validate_image(
        &values.base_image.from,
        &values.base_image.name,
        &values.base_image.workdir,
    )?;
    Ok(values.base_image)
}

pub(crate) fn plan(fs: &dyn FsOps, file: &Path) -> Result<Report, K8sError> {
    let image = load(fs, file)?;
    let containerfile = containerfile(&image.from, &image.name, &image.workdir)?;
    Ok(Report {
        image: image.name,
        base: image.from,
        containerfile,
        archive: None,
        digest: None,
    })
}

pub(crate) fn build(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: BuildInput,
) -> Result<Report, K8sError> {
    let image = load(fs, &input.file)?;
    archive_path(&input.archive)?;
    if fs.exists(input.archive.clone())? {
        let digest = verify_archive(k3s, &input.archive, &image.name)?;
        import_verified(k3s, &input.archive, &image.name, &digest)?;
        let rendered = containerfile(&image.from, &image.name, &image.workdir)?;
        return Ok(Report {
            image: image.name,
            base: image.from,
            containerfile: rendered,
            archive: Some(input.archive),
            digest: Some(digest),
        });
    }
    let parent = input
        .archive
        .parent()
        .ok_or_else(|| invalid("OCI archive requires a parent directory"))?;
    let FsResponse::Path(workdir) = fs.execute(FsRequest::CreateTempDir {
        parent: Some(parent.into()),
        prefix: "forge-image".into(),
    })?
    else {
        return Err(K8sError::Io("expected image staging directory".into()));
    };
    let result = build_in(fs, k3s, &workdir, image, input.archive);
    let cleanup = fs.execute(FsRequest::RemoveDirAll(workdir));
    let result = result?;
    cleanup?;
    Ok(result)
}

fn build_in(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    stage: &Path,
    image: Image,
    archive: PathBuf,
) -> Result<Report, K8sError> {
    fs.execute(FsRequest::CreateDirAll(stage.join("context")))?;
    let rendered = containerfile(&image.from, &image.name, &image.workdir)?;
    let staged_archive = stage.join("base.oci.tar");
    for (name, request) in [
        (
            "build OCI image",
            K3sRequest::BuildBaseImage {
                from: image.from.clone(),
                image: image.name.clone(),
                workdir: image.workdir,
                stage: stage.into(),
            },
        ),
        (
            "export OCI archive",
            K3sRequest::ExportBaseImage {
                image: image.name.clone(),
                stage: stage.into(),
            },
        ),
    ] {
        let response = k3s.execute(request)?;
        if response.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: name.into(),
                exit_code: response.exit_code,
                stderr: response.stderr,
            });
        }
    }
    let bytes = small_file(fs, &stage.join("digest"), 128)?;
    let digest = std::str::from_utf8(&bytes)
        .map_err(|_| invalid("invalid OCI digest"))?
        .trim();
    if !sha256_digest(digest) {
        return Err(invalid("invalid OCI digest"));
    }
    let archived = verify_archive(k3s, &staged_archive, &image.name)?;
    if archived != digest {
        return Err(invalid(
            "exported OCI archive digest differs from the build digest",
        ));
    }
    // Authorize publication atomically without replacing an existing archive.
    let published = k3s.execute(K3sRequest::PublishOciArchive {
        from: staged_archive.clone(),
        to: archive.clone(),
    })?;
    if published.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: "publish OCI archive".into(),
            exit_code: published.exit_code,
            stderr: published.stderr,
        });
    }
    import_verified(k3s, &staged_archive, &image.name, digest)?;
    Ok(Report {
        image: image.name,
        base: image.from,
        containerfile: rendered,
        archive: Some(archive),
        digest: Some(digest.to_owned()),
    })
}

pub(crate) fn import(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: BuildInput,
) -> Result<(), K8sError> {
    let image = load(fs, &input.file)?;
    archive_path(&input.archive)?;
    let digest = verify_archive(k3s, &input.archive, &image.name)?;
    import_verified(k3s, &input.archive, &image.name, &digest)
}

fn verify_archive(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    archive: &Path,
    image: &str,
) -> Result<String, K8sError> {
    let index = read_entry(k3s, archive, "index.json")?;
    let index: Value =
        serde_json::from_slice(&index).map_err(|_| invalid("invalid OCI archive index"))?;
    let [manifest] = index["manifests"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
    else {
        return Err(invalid("expected a single OCI image in the archive"));
    };
    let digest = manifest["digest"].as_str().unwrap_or_default();
    if manifest
        .pointer("/annotations/org.opencontainers.image.ref.name")
        .and_then(Value::as_str)
        != Some(image)
        || !sha256_digest(digest)
    {
        return Err(invalid(
            "OCI archive name or manifest digest differs from the declaration",
        ));
    }
    let hash = digest.strip_prefix("sha256:").expect("validated digest");
    let body = read_entry(k3s, archive, &format!("blobs/sha256/{hash}"))?;
    if format!("{:x}", Sha256::digest(&body)) != hash {
        return Err(invalid("OCI archive manifest checksum does not match"));
    }
    Ok(digest.to_owned())
}

fn read_entry(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    archive: &Path,
    entry: &str,
) -> Result<Vec<u8>, K8sError> {
    let result = k3s.execute(K3sRequest::ReadOciEntry {
        archive: archive.into(),
        entry: entry.into(),
    })?;
    if result.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: "inspect OCI archive".into(),
            exit_code: result.exit_code,
            stderr: result.stderr,
        });
    }
    Ok(result.stdout)
}

fn import_verified(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    archive: &Path,
    image: &str,
    digest: &str,
) -> Result<(), K8sError> {
    let result = k3s.execute(K3sRequest::ImportOciArchive {
        archive: archive.into(),
    })?;
    if result.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: "import OCI archive into K3s".into(),
            exit_code: result.exit_code,
            stderr: result.stderr,
        });
    }
    let (repo, _) = image
        .split_once(':')
        .ok_or_else(|| invalid("expected a versioned image name"))?;
    let reference = format!("{repo}@{digest}");
    let list = || -> Result<String, K8sError> {
        let result = k3s.execute(K3sRequest::ListLocalOciImages)?;
        if result.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "inspect local OCI images".into(),
                exit_code: result.exit_code,
                stderr: result.stderr,
            });
        }
        Ok(result.stdout_str())
    };
    let listed = list()?;
    if let Some(observed) = local_image_digest(&listed, &reference) {
        return if observed == digest {
            Ok(())
        } else {
            Err(invalid(
                "existing K3s digest reference points at different content",
            ))
        };
    }
    // Prefer a content-addressed source created by ctr --digests.
    let source = local_images(&listed)
        .find_map(|(name, observed)| {
            (observed == digest && (name == digest || name.ends_with(&format!("@{digest}"))))
                .then_some(name)
        })
        .or_else(|| (local_image_digest(&listed, image) == Some(digest)).then_some(image))
        .ok_or_else(|| invalid("K3s did not report the expected OCI manifest digest"))?;
    let result = k3s.execute(K3sRequest::PinLocalOciImage {
        source: source.into(),
        reference: reference.clone(),
    })?;
    if local_image_digest(&list()?, &reference) == Some(digest) {
        return Ok(());
    }
    Err(K8sError::CommandFailed {
        command: "register digest-pinned OCI image in K3s".into(),
        exit_code: result.exit_code,
        stderr: result.stderr,
    })
}

fn local_images(list: &str) -> impl Iterator<Item = (&str, &str)> {
    list.lines().filter_map(|line| {
        let mut columns = line.split_whitespace();
        let reference = columns.next()?;
        let digest = columns.nth(1)?;
        sha256_digest(digest).then_some((reference, digest))
    })
}

fn local_image_digest<'a>(list: &'a str, reference: &str) -> Option<&'a str> {
    local_images(list).find_map(|(name, digest)| (name == reference).then_some(digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::K3sConfig;
    use crate::k3s::args::build_k3s_process_request;
    use forge_clients::process::StdinPolicy;

    #[test]
    fn checked_in_declaration_builds_a_pinned_containerfile_without_a_shell() {
        let values: Values = serde_yaml_ng::from_str(include_str!(
            "../../../../../resources/deploy/k8s/environments/mission-control/forge-base.yaml"
        ))
        .unwrap();
        let image = values.base_image;
        let stage = PathBuf::from("/mnt/data/forge-image");
        let request = build_k3s_process_request(
            &K3sConfig::default(),
            &K3sRequest::BuildBaseImage {
                from: image.from.clone(),
                image: image.name.clone(),
                workdir: image.workdir,
                stage,
            },
        )
        .unwrap();
        assert_eq!(&request.argv[0], "buildah");
        assert!(request.argv.iter().any(|arg| arg == &image.name));
        let StdinPolicy::Bytes(bytes) = request.stdin else {
            panic!("Containerfile must use stdin")
        };
        let rendered = String::from_utf8(bytes).unwrap();
        assert!(rendered.starts_with(&format!("FROM {}\n", image.from)));
        assert!(rendered.contains("WORKDIR /workspace\n"));
        assert!(rendered.contains(&format!(
            "RUN [\"curl\", \"-fsSL\", \"-o\", \"pgdg-ACCC4CF8.asc\", \"{PGDG_KEY_URL}\"]"
        )));
        assert!(rendered.contains(&format!("{PGDG_KEY_SHA256}  pgdg-ACCC4CF8.asc")));
        assert!(rendered.contains("RUN [\"sha256sum\", \"-c\", \"pgdg-ACCC4CF8.asc.sha256sum\"]"));
        assert!(rendered.contains(
            "RUN [\"gpg\", \"--batch\", \"--yes\", \"--dearmor\", \"--output\", \"/usr/share/keyrings/postgresql-archive-keyring.gpg\", \"pgdg-ACCC4CF8.asc\"]"
        ));
        assert!(rendered.contains(
            "\"/etc/apt/sources.list.d/pgdg.sources\", \"Types: deb\", \"URIs: https://apt.postgresql.org/pub/repos/apt\", \"Suites: bookworm-pgdg\", \"Components: main\", \"Signed-By: /usr/share/keyrings/postgresql-archive-keyring.gpg\""
        ));
        assert!(rendered.contains("create_main_cluster = false"));
        assert!(!rendered.contains("trusted=yes"));
        assert!(rendered.contains(
            "RUN [\"apt-get\", \"install\", \"-y\", \"--no-install-recommends\", \"nodejs\", \"nftables\", \"binutils\", \"bubblewrap\", \"nats-server\", \"postgresql-16\"]"
        ));
        assert!(
            rendered.contains("RUN [\"rustup\", \"target\", \"add\", \"wasm32-unknown-unknown\"]")
        );
        assert!(rendered.contains("RUN [\"rustup\", \"component\", \"add\", \"rustfmt\"]"));
        let declaration = include_str!(
            "../../../../../resources/deploy/k8s/environments/mission-control/forge-base.yaml"
        );
        for probe in [
            "\"node\", \"--version\"",
            "\"helm\", \"version\"",
            "\"nft\", \"--version\"",
            "wasm32-unknown-unknown",
            "\"rustfmt\", \"--version\"",
            "\"readelf\", \"--version\"",
            "\"nm\", \"--version\"",
            "\"bwrap\", \"--version\"",
            "\"nats-server\", \"--version\"",
            "\"/usr/lib/postgresql/16/bin/initdb\", \"--version\"",
        ] {
            assert!(
                declaration.contains(probe),
                "forge-base smoke missing {probe}"
            );
        }
        assert!(rendered.contains(
            "\
WORKDIR /tmp
RUN [\"curl\", \"-fsSL\", \"-o\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"https://get.helm.sh/helm-v4.3.2-linux-amd64.tar.gz\"]
RUN [\"curl\", \"-fsSL\", \"-o\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\", \"https://get.helm.sh/helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
RUN [\"sha256sum\", \"-c\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
RUN [\"tar\", \"-xzf\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"-C\", \"/usr/local/bin\", \"--strip-components=1\", \"linux-amd64/helm\"]
RUN [\"rm\", \"-f\", \"helm-v4.3.2-linux-amd64.tar.gz\", \"helm-v4.3.2-linux-amd64.tar.gz.sha256sum\"]
WORKDIR /workspace
"
        ));
        for line in rendered.lines() {
            if let Some(exec_json) = line.strip_prefix("RUN ") {
                let argv: Vec<String> = serde_json::from_str(exec_json)
                    .unwrap_or_else(|err| panic!("RUN line must be JSON exec form: {line}: {err}"));
                assert!(!argv.is_empty());
            }
        }
        assert!(!rendered.contains("RUN apt"));
        assert!(validate_image(&image.from, &image.name, "/workspace\nRUN id").is_err());
        assert!(validate_image("docker.io/library/rust", &image.name, "/workspace").is_err());
    }
}
