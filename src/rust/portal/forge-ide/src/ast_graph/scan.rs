use crate::{
    filesystem::{EntryKind, FsError, FsRequest, FsResponse},
    model::Name,
    task::InspectError,
};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use std::{
    cmp::Ordering,
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::syntax_helpers::analyze_file;
use super::{AstFile, AstFileStatus, AstGraphLimits, AstGraphReport, UnsupportedPath};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstGraphRequest {
    Workspace,
}

pub struct AstGraphTask<C> {
    client: C,
    limits: AstGraphLimits,
    excluded: Vec<OsString>,
}

impl<C> AstGraphTask<C> {
    pub fn new(
        client: C,
        limits: AstGraphLimits,
        excluded: Vec<OsString>,
    ) -> Result<Self, InspectError> {
        limits.validate()?;
        if excluded.len() > 128
            || excluded.iter().any(|name| {
                name.is_empty()
                    || Path::new(name).components().count() != 1
                    || !matches!(
                        Path::new(name).components().next(),
                        Some(std::path::Component::Normal(_))
                    )
            })
        {
            return Err(InspectError::Configuration(
                "exclusions must be at most 128 single native names",
            ));
        }
        Ok(Self {
            client,
            limits,
            excluded,
        })
    }
}

struct ScanState {
    entries: usize,
    rust_files: usize,
    bytes_read: usize,
    charged: usize,
    complete: bool,
    files: Vec<AstFile>,
    unsupported_paths: Vec<UnsupportedPath>,
}

impl<C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>> Task
    for AstGraphTask<C>
{
    type Input = AstGraphRequest;
    type Output = AstGraphReport;
    type Error = InspectError;

    fn run(&self, _: AstGraphRequest) -> Result<AstGraphReport, InspectError> {
        let mut state = ScanState {
            entries: 1,
            rust_files: 0,
            bytes_read: 0,
            charged: 0,
            complete: true,
            files: Vec::new(),
            unsupported_paths: Vec::new(),
        };
        self.scan_dir(Path::new(""), 0, &mut state)?;
        state.files.sort_by(|a, b| a.path.cmp(&b.path));
        state.unsupported_paths.sort_by(cmp_unsupported_path);
        Ok(AstGraphReport {
            format_version: 1,
            complete: state.complete,
            entries_scanned: state.entries,
            rust_files: state.rust_files,
            bytes_read: state.bytes_read,
            files: state.files,
            unsupported_paths: state.unsupported_paths,
        })
    }
}

impl<C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>> AstGraphTask<C> {
    fn scan_dir(
        &self,
        path: &Path,
        depth: usize,
        state: &mut ScanState,
    ) -> Result<(), InspectError> {
        if depth > self.limits.max_depth {
            return Err(InspectError::Limit("directory depth"));
        }
        let response = self.client.execute(FsRequest::List {
            path: path.to_owned(),
            max_entries: self.limits.max_entries - state.entries,
        });
        let mut entries = match response {
            Ok(FsResponse::Listed(entries)) => entries,
            Ok(_) => return Err(InspectError::Protocol("expected directory listing")),
            Err(FsError::LimitExceeded { .. }) => return Err(InspectError::Limit("entries")),
            Err(_) => {
                state.complete = false;
                return Ok(());
            }
        };
        if entries.len() > self.limits.max_entries - state.entries {
            return Err(InspectError::Limit("entries"));
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.windows(2).any(|w| w[0].name == w[1].name)
            || entries.iter().any(|e| {
                !matches!(
                    Path::new(&e.name).components().next(),
                    Some(std::path::Component::Normal(_))
                ) || Path::new(&e.name).components().count() != 1
            })
        {
            return Err(InspectError::Protocol("invalid or duplicate entry name"));
        }
        state.entries += entries.len();
        for entry in entries {
            if self.excluded.contains(&entry.name) {
                continue;
            }
            let child_path = path.join(&entry.name);
            match entry.kind {
                EntryKind::Directory => match try_utf8_rel_path(&child_path) {
                    Ok(_) => self.scan_dir(&child_path, depth + 1, state)?,
                    Err(components) => {
                        state.complete = false;
                        state.unsupported_paths.push(UnsupportedPath {
                            components,
                            reason: "non_utf8_directory_path".to_owned(),
                        });
                    }
                },
                EntryKind::File => {
                    if child_path.extension() == Some(std::ffi::OsStr::new("rs")) {
                        state.rust_files += 1;
                        match try_utf8_rel_path(&child_path) {
                            Ok(rel_path) => {
                                let ast_file = self.scan_rust_file(
                                    &child_path,
                                    rel_path,
                                    entry.size_bytes,
                                    state,
                                )?;
                                state.files.push(ast_file);
                            }
                            Err(components) => {
                                state.complete = false;
                                state.unsupported_paths.push(UnsupportedPath {
                                    components,
                                    reason: "non_utf8_rust_file_path".to_owned(),
                                });
                            }
                        }
                    }
                }
                EntryKind::Symlink | EntryKind::Other => {}
            }
        }
        Ok(())
    }

    fn scan_rust_file(
        &self,
        path: &Path,
        rel_path: String,
        size: u64,
        state: &mut ScanState,
    ) -> Result<AstFile, InspectError> {
        if size > self.limits.max_file_bytes as u64 {
            state.complete = false;
            return Ok(AstFile::empty(
                rel_path,
                String::new(),
                0,
                AstFileStatus::TooLarge,
            ));
        }
        let remaining = self.limits.max_total_bytes - state.charged;
        if remaining == 0 {
            return Err(InspectError::Limit("total source bytes"));
        }
        let budget = remaining.min(self.limits.max_file_bytes);
        let response = self.client.execute(FsRequest::Read {
            path: PathBuf::from(path),
            max_bytes: budget,
        });
        let bytes = match response {
            Ok(FsResponse::Read(bytes)) => bytes,
            Ok(_) => return Err(InspectError::Protocol("expected file bytes")),
            Err(error) => {
                state.charged += budget;
                state.complete = false;
                return Ok(AstFile::empty(
                    rel_path,
                    String::new(),
                    0,
                    AstFileStatus::Unreadable {
                        message: error.to_string(),
                    },
                ));
            }
        };
        if bytes.len() > budget {
            return Err(InspectError::Protocol("client exceeded read budget"));
        }
        state.charged += bytes.len();
        state.bytes_read += bytes.len();
        let sha256 = hex_digest(&crate::source::digest(&bytes));
        if bytes.contains(&0) {
            state.complete = false;
            return Ok(AstFile::empty(rel_path, sha256, 0, AstFileStatus::Binary));
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(s) => s,
            Err(_) => {
                state.complete = false;
                return Ok(AstFile::empty(rel_path, sha256, 0, AstFileStatus::Binary));
            }
        };
        let lines = text.lines().count();
        match analyze_file(text, &self.limits) {
            Ok(parsed) => {
                if parsed.imports_truncated || parsed.references_truncated {
                    state.complete = false;
                }
                Ok(AstFile {
                    path: rel_path,
                    sha256,
                    lines,
                    status: AstFileStatus::Parsed,
                    imports: parsed.imports,
                    modules: parsed.modules,
                    includes: parsed.includes,
                    declarations: parsed.declarations,
                    file_references: parsed.file_references,
                    imports_truncated: parsed.imports_truncated,
                    references_truncated: parsed.references_truncated,
                    has_item_macros: parsed.has_item_macros,
                    has_dynamic_include: parsed.has_dynamic_include,
                })
            }
            Err(error) => {
                state.complete = false;
                Ok(AstFile::empty(
                    rel_path,
                    sha256,
                    lines,
                    AstFileStatus::SyntaxUnavailable { error },
                ))
            }
        }
    }
}

fn try_utf8_rel_path(path: &Path) -> Result<String, Vec<Name>> {
    let mut utf8_parts = Vec::new();
    let mut native_parts = Vec::new();
    let mut non_utf8 = false;
    for component in path.components() {
        if let std::path::Component::Normal(part) = component {
            match part.to_str() {
                Some(text) if !non_utf8 => utf8_parts.push(text.to_owned()),
                _ => non_utf8 = true,
            }
            native_parts.push(Name::from_native(part));
        }
    }
    if non_utf8 {
        Err(native_parts)
    } else {
        Ok(utf8_parts.join("/"))
    }
}

fn cmp_name(a: &Name, b: &Name) -> Ordering {
    let tag = |n: &Name| match n {
        Name::Utf8(_) => 0u8,
        Name::UnixBytes(_) => 1u8,
        Name::WindowsWide(_) => 2u8,
        Name::EncodedBytes(_) => 3u8,
    };
    tag(a).cmp(&tag(b)).then_with(|| match (a, b) {
        (Name::Utf8(x), Name::Utf8(y)) => x.cmp(y),
        (Name::UnixBytes(x), Name::UnixBytes(y)) => x.cmp(y),
        (Name::WindowsWide(x), Name::WindowsWide(y)) => x.cmp(y),
        (Name::EncodedBytes(x), Name::EncodedBytes(y)) => x.cmp(y),
        _ => Ordering::Equal,
    })
}

fn cmp_unsupported_path(a: &UnsupportedPath, b: &UnsupportedPath) -> Ordering {
    for (ca, cb) in a.components.iter().zip(b.components.iter()) {
        let ord = cmp_name(ca, cb);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.components
        .len()
        .cmp(&b.components.len())
        .then_with(|| a.reason.cmp(&b.reason))
}

fn hex_digest(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
