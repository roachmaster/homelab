//! Compare the package resolutions committed by independent shipping workspaces.
use super::{file, manifests, violation};
use crate::{RepoFsRequest, RepoFsResponse, RepoToolError};
use forge_core::io_client::IoClient;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Lock {
    package: Vec<Package>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Package {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
}

/// Cargo's compatibility boundary is the first nonzero major/minor/patch.
/// Require identical pins within that series, including prerelease and build suffixes.
fn release_series(version: &str) -> Option<String> {
    let core = version.split(['+', '-']).next()?;
    let components: Vec<_> = core.split('.').collect();
    let [major, minor, patch] = components.as_slice() else {
        return None;
    };
    let numbers = [major, minor, patch].map(|value| value.parse::<u64>().ok());
    match numbers {
        [Some(0), Some(0), Some(_)] => Some(core.to_owned()),
        [Some(0), Some(_), Some(_)] => Some(format!("0.{minor}")),
        [Some(_), Some(_), Some(_)] => Some(major.to_string()),
        _ => None,
    }
}

#[derive(Default)]
struct Resolutions {
    first: BTreeMap<(String, String), (Package, PathBuf)>,
}

impl Resolutions {
    fn record(&mut self, path: &Path, package: Package) -> Result<(), RepoToolError> {
        let series = release_series(&package.version).ok_or_else(|| {
            violation(
                path,
                format!("invalid version for {}: {}", package.name, package.version),
            )
        })?;
        if package
            .source
            .as_deref()
            .is_some_and(|s| s.starts_with("registry+") || s.starts_with("sparse+"))
            && !package
                .checksum
                .as_ref()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(violation(
                path,
                format!("missing or invalid registry checksum for {}", package.name),
            ));
        }
        let key = (package.name.clone(), series);
        if let Some((first, other)) = self.first.get(&key) {
            if *first != package {
                return Err(violation(
                    path,
                    format!(
                        "{} resolution differs from {}: {} ({:?}, {:?}) versus {} ({:?}, {:?})",
                        package.name,
                        other.display(),
                        first.version,
                        first.source,
                        first.checksum,
                        package.version,
                        package.source,
                        package.checksum
                    ),
                ));
            }
        } else {
            self.first.insert(key, (package, path.to_owned()));
        }
        Ok(())
    }
}

pub(crate) fn audit<F>(fs: &F, root: &Path) -> Result<usize, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    for retired in ["Cargo.toml", "Cargo.lock"] {
        let path = root.join(retired);
        if file(fs, &path)? {
            return Err(violation(&path, "retired single-root shipping input"));
        }
    }
    let mut resolutions = Resolutions::default();
    for manifest in manifests(fs, root)? {
        let path = manifest.with_file_name("Cargo.lock");
        let RepoFsResponse::Bytes(bytes) = fs.execute(RepoFsRequest::ReadBytes(path.clone()))?
        else {
            return Err(violation(&path, "expected lockfile bytes"));
        };
        let text = std::str::from_utf8(&bytes).map_err(|e| violation(&path, e))?;
        let lock: Lock = toml::from_str(text).map_err(|e| violation(&path, e))?;
        if lock.package.is_empty() {
            return Err(violation(&path, "empty shipping lockfile"));
        }
        for package in lock.package {
            resolutions.record(&path, package)?;
        }
    }
    Ok(resolutions.first.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(version: &str, registry: &str, checksum: char) -> Package {
        Package {
            name: "example".into(),
            version: version.into(),
            source: Some(format!("registry+{registry}")),
            checksum: Some(checksum.to_string().repeat(64)),
        }
    }

    #[test]
    fn independent_locks_agree_within_a_series_and_preserve_incompatible_pins() {
        let mut pins = Resolutions::default();
        let a = Path::new("kernel/Cargo.lock");
        let b = Path::new("ci/Cargo.lock");
        for version in ["1.2.3", "0.30.1", "0.31.3", "0.0.1", "0.0.2"] {
            pins.record(a, pin(version, "crates.io", 'a')).unwrap();
            pins.record(b, pin(version, "crates.io", 'a')).unwrap();
        }
        for other in [
            pin("1.4.0", "crates.io", 'a'),
            pin("0.30.2", "crates.io", 'a'),
            pin("1.2.3", "mirror", 'a'),
            pin("1.2.3", "crates.io", 'b'),
        ] {
            let error = pins.record(b, other).unwrap_err().to_string();
            assert!(
                error.contains("kernel/Cargo.lock")
                    && error.contains("ci/Cargo.lock")
                    && error.contains("example")
            );
        }
        assert_eq!(pins.first.len(), 5);
    }
}
