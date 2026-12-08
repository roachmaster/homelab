//! Turn a bounded git archive into a stored preview zip.

use std::path::Path;

use forge_clients::boot::FacadeProvider;

use super::archive::{read_archive, read_archive_with_facade};
use super::limits::{content_type, path_ok, MAX_ARTIFACT, MAX_ENTRIES};
use super::tar::parse_tar;
use super::zip::zip_write;

/// Package a bounded source archive already supplied by the selected transport.
pub fn build_from_archive(archive: &[u8], directory: &str) -> Result<Vec<u8>, String> {
    let entries = parse_tar(archive)?;
    let prefix = format!("{directory}/");
    let mut total = 0usize;
    let mut seen: Vec<String> = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for member in &entries {
        if member.is_dir {
            continue;
        }
        let Some(relative) = member.name.strip_prefix(&prefix) else {
            return Err("unsupported preview entry".to_string());
        };
        let relative = relative.to_string();
        if !path_ok(&relative)
            || !member.is_file
            || content_type(&relative).is_none()
            || seen.contains(&relative)
            || seen.len() >= MAX_ENTRIES
        {
            return Err("unsupported preview entry".to_string());
        }
        let data = &archive[member.data_range.0..member.data_range.1];
        total += data.len();
        if total > MAX_ARTIFACT {
            return Err("preview files exceed limit".to_string());
        }
        seen.push(relative.clone());
        files.push((relative, data.to_vec()));
    }
    if !seen.iter().any(|name| name == "index.html") {
        return Err("preview index missing or artifact exceeds limit".to_string());
    }
    let output = zip_write(&files);
    if output.len() > MAX_ARTIFACT {
        return Err("preview index missing or artifact exceeds limit".to_string());
    }
    Ok(output)
}

pub fn build(repository: &Path, revision: &str, directory: &str) -> Result<Vec<u8>, String> {
    let archive = read_archive(repository, revision, directory)?;
    build_from_archive(&archive, directory)
}

pub fn build_with_facade(
    facade: &FacadeProvider,
    repository: &Path,
    revision: &str,
    directory: &str,
) -> Result<Vec<u8>, String> {
    let archive = read_archive_with_facade(facade, repository, revision, directory)?;
    build_from_archive(&archive, directory)
}
