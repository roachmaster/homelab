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
    digest: Option<String>,
    #[serde(default)]
    recipe: ImageRecipe,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ImageRecipe {
    #[default]
    Base,
    ProxyBase,
    NativeCi,
}

pub(crate) fn sha256_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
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
    let source_pinned = base.rsplit_once('@').is_some_and(|(repo, digest)| {
        repo.split('/').count() >= 2
            && repo.split('/').all(image_component)
            && sha256_digest(digest)
    });
    let local_tag = image
        .strip_prefix("localhost/")
        .and_then(|name| name.split_once(':'))
        .is_some_and(|(repo, tag)| {
            image_component(repo) && image_component(tag) && tag != "latest"
        });
    let absolute_workdir = workdir
        .strip_prefix('/')
        .is_some_and(|path| path.split('/').all(image_component));
    if !source_pinned || !local_tag || !absolute_workdir {
        return Err(invalid("base image requires a pinned source, a versioned localhost destination and an absolute workdir"));
    }
    Ok(())
}

pub(crate) fn containerfile(
    base: &str,
    image: &str,
    workdir: &str,
    recipe: ImageRecipe,
) -> Result<String, K8sError> {
    validate_image(base, image, workdir)?;
    let mut builder = String::new();
    let steps = match recipe {
        ImageRecipe::Base => "RUN [\"apt-get\", \"update\"]\nRUN [\"apt-get\", \"install\", \"-y\", \"--no-install-recommends\", \"nodejs\"]\nRUN [\"apt-get\", \"clean\"]\n",
        ImageRecipe::ProxyBase
            if base.starts_with("docker.io/library/rust@")
                && image.starts_with("localhost/forge-base:") =>
        {
            "COPY --chmod=0555 forge-proxy-bootstrap forge-workspace-control /usr/lib/forge/\n"
        }
        ImageRecipe::ProxyBase => {
            return Err(invalid(
                "proxy base requires the pinned Rust parent and shared Forge image name",
            ))
        }
        ImageRecipe::NativeCi
            if base.starts_with("docker.io/library/ubuntu@")
                && image.starts_with("localhost/forge-native-ci:") =>
        {
            let shared: Values = serde_yaml_ng::from_str(include_str!(
                "../../../../../resources/deploy/k8s/environments/mission-control/forge-base.yaml"
            ))
            .map_err(|_| invalid("invalid shared Rust builder declaration"))?;
            validate_image(
                &shared.base_image.from,
                &shared.base_image.name,
                &shared.base_image.workdir,
            )?;
            if !shared
                .base_image
                .from
                .starts_with("docker.io/library/rust@sha256:")
            {
                return Err(invalid(
                    "coverage builder requires the pinned shared Rust image",
                ));
            }
            builder = format!(
                "FROM {} AS coverage-tools\n{}\n",
                shared.base_image.from,
                include_str!("../../resources/native-ci-coverage.containerfile")
            );
            include_str!("../../resources/native-ci-image.containerfile")
        }
        ImageRecipe::NativeCi => return Err(invalid("native CI requires a pinned Ubuntu image")),
    };
    Ok(format!(
        "{builder}FROM {base}\nLABEL org.opencontainers.image.title=\"Forge base\"\nWORKDIR {workdir}\n{steps}"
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
    if values
        .base_image
        .digest
        .as_deref()
        .is_some_and(|value| !sha256_digest(value))
    {
        return Err(invalid("invalid baseImage.digest"));
    }
    Ok(values.base_image)
}

pub(crate) fn plan(fs: &dyn FsOps, file: &Path) -> Result<Report, K8sError> {
    let image = load(fs, file)?;
    let containerfile = containerfile(&image.from, &image.name, &image.workdir, image.recipe)?;
    Ok(Report {
        image: image.name,
        base: image.from,
        containerfile,
        archive: None,
        digest: image.digest,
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
        let digest = image
            .digest
            .as_deref()
            .ok_or_else(|| invalid("an existing OCI archive requires a pinned baseImage.digest"))?;
        verify_archive(k3s, &input.archive, &image.name, digest)?;
        import_verified(k3s, &input.archive, &image.name, digest)?;
        let rendered = containerfile(&image.from, &image.name, &image.workdir, image.recipe)?;
        return Ok(Report {
            image: image.name,
            base: image.from,
            containerfile: rendered,
            archive: Some(input.archive),
            digest: Some(digest.to_owned()),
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
    let rendered = containerfile(&image.from, &image.name, &image.workdir, image.recipe)?;
    if image.recipe == ImageRecipe::ProxyBase {
        super::proxy_tools::prepare(fs, k3s, &stage.join("context"))?;
    }
    let staged_archive = stage.join("base.oci.tar");
    for (name, request) in [
        (
            "build OCI image",
            K3sRequest::BuildBaseImage {
                from: image.from.clone(),
                image: image.name.clone(),
                workdir: image.workdir,
                recipe: image.recipe,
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
    if image
        .digest
        .as_deref()
        .is_some_and(|pinned| pinned != digest)
    {
        return Err(invalid(
            "built OCI manifest digest differs from baseImage.digest",
        ));
    }
    verify_archive(k3s, &staged_archive, &image.name, digest)?;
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
    let digest = image
        .digest
        .as_deref()
        .ok_or_else(|| invalid("baseImage.digest is required to import a reviewed archive"))?;
    archive_path(&input.archive)?;
    verify_archive(k3s, &input.archive, &image.name, digest)?;
    import_verified(k3s, &input.archive, &image.name, digest)
}

fn verify_archive(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    archive: &Path,
    image: &str,
    digest: &str,
) -> Result<(), K8sError> {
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
    if manifest["digest"] != digest
        || manifest
            .pointer("/annotations/org.opencontainers.image.ref.name")
            .and_then(Value::as_str)
            != Some(image)
    {
        return Err(invalid(
            "OCI archive name or manifest digest differs from the declaration",
        ));
    }
    let hash = digest
        .strip_prefix("sha256:")
        .filter(|_| sha256_digest(digest))
        .ok_or_else(|| invalid("invalid OCI manifest digest"))?;
    let body = read_entry(k3s, archive, &format!("blobs/sha256/{hash}"))?;
    if format!("{:x}", Sha256::digest(&body)) != hash {
        return Err(invalid("OCI archive manifest checksum does not match"));
    }
    Ok(())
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
                recipe: image.recipe,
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
        assert!(rendered.contains(
            "RUN [\"apt-get\", \"install\", \"-y\", \"--no-install-recommends\", \"nodejs\"]"
        ));
        assert!(!rendered.contains("RUN apt"));
        assert!(validate_image(&image.from, &image.name, "/workspace\nRUN id").is_err());
        assert!(validate_image("docker.io/library/rust", &image.name, "/workspace").is_err());
    }

    #[test]
    fn native_ci_image_recipe_uses_an_immutable_noble_base_and_argv_steps() {
        let declaration: Values = serde_yaml_ng::from_str(include_str!(
            "../../../../../resources/deploy/k8s/environments/mission-control/forge-native-ci-image.yaml"
        ))
        .unwrap();
        let image = declaration.base_image;
        let result = containerfile(&image.from, &image.name, &image.workdir, image.recipe).unwrap();
        assert!(result.contains("RUN [\"apt-get\", \"install\""));
        assert!(result.contains("\"sudo\""));
        let base: Values = serde_yaml_ng::from_str(include_str!(
            "../../../../../resources/deploy/k8s/environments/mission-control/forge-base.yaml"
        ))
        .unwrap();
        assert!(result.starts_with(&format!(
            "FROM {} AS coverage-tools\n",
            base.base_image.from
        )));
        assert!(result
            .contains("\"install\", \"cargo-llvm-cov\", \"--version\", \"=0.9.2\", \"--locked\""));
        assert!(result.contains("COPY --from=coverage-tools --chmod=0555"));
        assert!(result.contains("RUN [\"/usr/local/libexec/forge-ci-tools/cargo-llvm-cov\", \"llvm-cov\", \"--version\"]"));
        let broker: serde_yaml_ng::Value = serde_yaml_ng::from_str(include_str!(
            "../../../../../resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml"
        ))
        .unwrap();
        let (_, digest) = broker["image"].as_str().unwrap().split_once('@').unwrap();
        assert!(result.contains(&format!(
            "library/nats@{digest} /usr/local/bin/nats-server /usr/local/bin/nats-server"
        )));
        assert!(result.contains("/usr/bin/helm /usr/bin/helm"));
        let rust = image.from.replace("library/ubuntu", "library/rust");
        assert!(containerfile(&rust, &image.name, &image.workdir, image.recipe).is_err());
    }
}
