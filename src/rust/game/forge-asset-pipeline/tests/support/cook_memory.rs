//! In-memory filesystem and scripted rasterizer shared by title acceptance tests.
use forge_asset_pipeline::{
    AssetFsRequest, AssetFsResponse, CookError, RasterProcRequest, RasterProcResponse,
};
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct MemAssetFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dirs: Arc<Mutex<BTreeSet<PathBuf>>>,
    symlinks: Arc<Mutex<BTreeMap<PathBuf, PathBuf>>>,
    exes: Arc<Mutex<BTreeMap<String, PathBuf>>>,
    exe_resolve_budget: Arc<Mutex<BTreeMap<String, usize>>>,
    removed_dirs: Arc<Mutex<Vec<PathBuf>>>,
    temp_seq: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
}

impl MemAssetFs {
    pub fn insert_file(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let p = path.into();
        let mut cur = p.parent();
        let mut dirs = self.dirs.lock().unwrap();
        while let Some(d) = cur {
            if d.as_os_str().is_empty() {
                break;
            }
            dirs.insert(d.to_path_buf());
            cur = d.parent();
        }
        self.files.lock().unwrap().insert(p, bytes.into());
    }

    pub fn insert_exe(&self, name: &str, path: impl Into<PathBuf>) {
        let p = path.into();
        self.insert_file(p.clone(), format!("fake-{name}").into_bytes());
        self.exes.lock().unwrap().insert(name.to_string(), p);
    }

    pub fn limit_exe_resolves(&self, name: &str, max_hits: usize) {
        self.exe_resolve_budget
            .lock()
            .unwrap()
            .insert(name.to_string(), max_hits);
    }

    pub fn get_file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path.as_ref()).cloned()
    }

    pub fn has_scratch_prefix(&self, parent: &Path, prefix: &str) -> bool {
        let matches_prefix = |p: &Path| {
            p.strip_prefix(parent).ok().is_some_and(|rel| {
                rel.components()
                    .next()
                    .and_then(|c| c.as_os_str().to_str())
                    .is_some_and(|name| name.starts_with(prefix))
            })
        };
        self.files.lock().unwrap().keys().any(|p| matches_prefix(p))
            || self.dirs.lock().unwrap().iter().any(|p| matches_prefix(p))
            || self
                .symlinks
                .lock()
                .unwrap()
                .keys()
                .any(|p| matches_prefix(p))
    }

    pub fn removed_dirs(&self) -> Vec<PathBuf> {
        self.removed_dirs.lock().unwrap().clone()
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    fn resolve_symlink_path(&self, path: &Path) -> PathBuf {
        let symlinks = self.symlinks.lock().unwrap();
        for (link, target) in symlinks.iter() {
            if let Ok(rest) = path.strip_prefix(link) {
                let base = link.parent().unwrap_or_else(|| Path::new("/")).join(target);
                return if rest.as_os_str().is_empty() {
                    base
                } else {
                    base.join(rest)
                };
            }
        }
        path.to_path_buf()
    }
}

impl IoClient for MemAssetFs {
    type Request = AssetFsRequest;
    type Response = AssetFsResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        match request {
            AssetFsRequest::ReadBytes(p) => {
                let resolved = self.resolve_symlink_path(&p);
                self.files
                    .lock()
                    .unwrap()
                    .get(&resolved)
                    .cloned()
                    .map(AssetFsResponse::Bytes)
                    .ok_or_else(|| CookError::Io(format!("missing {}", p.display())))
            }
            AssetFsRequest::WriteBytes { path, bytes } => {
                self.insert_file(path, bytes);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CopyFile { from, to } => {
                let resolved = self.resolve_symlink_path(&from);
                let data = self
                    .files
                    .lock()
                    .unwrap()
                    .get(&resolved)
                    .cloned()
                    .ok_or_else(|| CookError::Io(format!("missing {}", from.display())))?;
                self.insert_file(to, data);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateDirAll(p) => {
                let mut cur = Some(p.as_path());
                let mut dirs = self.dirs.lock().unwrap();
                while let Some(d) = cur {
                    if d.as_os_str().is_empty() {
                        break;
                    }
                    dirs.insert(d.to_path_buf());
                    cur = d.parent();
                }
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::ListDir(p) => {
                let resolved = self.resolve_symlink_path(&p);
                let mut names = BTreeSet::new();
                for k in self.files.lock().unwrap().keys() {
                    if k.parent() == Some(resolved.as_path()) {
                        if let Some(n) = k.file_name().and_then(|s| s.to_str()) {
                            names.insert(n.to_string());
                        }
                    }
                }
                for d in self.dirs.lock().unwrap().iter() {
                    if d.parent() == Some(resolved.as_path()) {
                        if let Some(n) = d.file_name().and_then(|s| s.to_str()) {
                            names.insert(n.to_string());
                        }
                    }
                }
                Ok(AssetFsResponse::Entries(names.into_iter().collect()))
            }
            AssetFsRequest::IsDir(p) => {
                let resolved = self.resolve_symlink_path(&p);
                Ok(AssetFsResponse::Bool(
                    self.dirs.lock().unwrap().contains(&resolved),
                ))
            }
            AssetFsRequest::IsSymlink(p) => Ok(AssetFsResponse::Bool(
                self.symlinks.lock().unwrap().contains_key(&p),
            )),
            AssetFsRequest::Exists(p) => {
                let exists = self.symlinks.lock().unwrap().contains_key(&p)
                    || self.files.lock().unwrap().contains_key(&p)
                    || self.dirs.lock().unwrap().contains(&p);
                Ok(AssetFsResponse::Bool(exists))
            }
            AssetFsRequest::ReadLink(p) => self
                .symlinks
                .lock()
                .unwrap()
                .get(&p)
                .cloned()
                .map(AssetFsResponse::Path)
                .ok_or_else(|| CookError::Io(format!("not a symlink: {}", p.display()))),
            AssetFsRequest::SymlinkDir { target, link } => {
                self.symlinks.lock().unwrap().insert(link, target);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::Rename { from, to } => {
                let sym = self.symlinks.lock().unwrap().remove(&from);
                if let Some(target) = sym {
                    self.symlinks.lock().unwrap().insert(to, target);
                    return Ok(AssetFsResponse::Unit);
                }
                let file_bytes = self.files.lock().unwrap().remove(&from);
                if let Some(bytes) = file_bytes {
                    self.insert_file(to, bytes);
                    return Ok(AssetFsResponse::Unit);
                }
                let is_src_dir = self.dirs.lock().unwrap().contains(&from);
                if is_src_dir {
                    if self.dirs.lock().unwrap().contains(&to) {
                        return Err(CookError::Io(format!(
                            "destination exists: {}",
                            to.display()
                        )));
                    }
                    let mut files = self.files.lock().unwrap();
                    let moving_files: Vec<(PathBuf, Vec<u8>)> = files
                        .iter()
                        .filter(|(k, _)| k.starts_with(&from))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    for (k, _) in &moving_files {
                        files.remove(k);
                    }
                    for (k, v) in moving_files {
                        let rel = k.strip_prefix(&from).unwrap();
                        files.insert(to.join(rel), v);
                    }
                    let mut dirs = self.dirs.lock().unwrap();
                    let moving_dirs: Vec<PathBuf> = dirs
                        .iter()
                        .filter(|d| d.starts_with(&from))
                        .cloned()
                        .collect();
                    for d in &moving_dirs {
                        dirs.remove(d);
                    }
                    for d in moving_dirs {
                        let rel = d.strip_prefix(&from).unwrap();
                        dirs.insert(if rel.as_os_str().is_empty() {
                            to.clone()
                        } else {
                            to.join(rel)
                        });
                    }
                    return Ok(AssetFsResponse::Unit);
                }
                Err(CookError::Io(format!("missing source {}", from.display())))
            }
            AssetFsRequest::RemoveDir(p) => {
                self.dirs.lock().unwrap().remove(&p);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::RemoveDirAll(p) => {
                self.removed_dirs.lock().unwrap().push(p.clone());
                self.files.lock().unwrap().retain(|k, _| !k.starts_with(&p));
                self.dirs.lock().unwrap().retain(|d| !d.starts_with(&p));
                self.symlinks
                    .lock()
                    .unwrap()
                    .retain(|k, _| !k.starts_with(&p));
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateTempDir { parent, prefix } => {
                let n = self.temp_seq.fetch_add(1, Ordering::Relaxed);
                let dir = parent.join(format!("{prefix}{n}"));
                self.dirs.lock().unwrap().insert(dir.clone());
                Ok(AssetFsResponse::Path(dir))
            }
            AssetFsRequest::ResolveExecutable(name) => {
                let mut budgets = self.exe_resolve_budget.lock().unwrap();
                if let Some(remaining) = budgets.get_mut(&name) {
                    if *remaining == 0 {
                        return Ok(AssetFsResponse::OptionalPath(None));
                    }
                    *remaining -= 1;
                }
                Ok(AssetFsResponse::OptionalPath(
                    self.exes.lock().unwrap().get(&name).cloned(),
                ))
            }
        }
    }
}

#[derive(Clone)]
pub enum ProcScript {
    ExitError {
        call_index: usize,
        code: i32,
        stderr: String,
    },
    Halt {
        call_index: usize,
        message: String,
    },
}

#[derive(Clone)]
pub struct FakeRasterProc {
    fs: MemAssetFs,
    calls: Arc<AtomicUsize>,
    recorded: Arc<Mutex<Vec<RasterProcRequest>>>,
    script: Arc<Mutex<Option<ProcScript>>>,
}

impl FakeRasterProc {
    pub fn new(fs: MemAssetFs) -> Self {
        Self {
            fs,
            calls: Arc::new(AtomicUsize::new(0)),
            recorded: Arc::new(Mutex::new(Vec::new())),
            script: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_script(fs: MemAssetFs, script: ProcScript) -> Self {
        Self {
            fs,
            calls: Arc::new(AtomicUsize::new(0)),
            recorded: Arc::new(Mutex::new(Vec::new())),
            script: Arc::new(Mutex::new(Some(script))),
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    pub fn recorded(&self) -> Vec<RasterProcRequest> {
        self.recorded.lock().unwrap().clone()
    }
}

fn fake_png_dims(w: u32, h: u32) -> Vec<u8> {
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = Vec::with_capacity(12 + data.len());
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        let crc = forge_asset_pipeline::png::crc32(&c[4..]);
        c.extend_from_slice(&crc.to_be_bytes());
        c
    }
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend_from_slice(&chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&chunk(
        b"IDAT",
        &[
            0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01,
        ],
    ));
    out.extend_from_slice(&chunk(b"IEND", &[]));
    out
}

impl IoClient for FakeRasterProc {
    type Request = RasterProcRequest;
    type Response = RasterProcResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let call_idx = self.calls.fetch_add(1, Ordering::Relaxed);
        self.recorded.lock().unwrap().push(request.clone());
        if let Some(script) = self.script.lock().unwrap().clone() {
            match script {
                ProcScript::ExitError {
                    call_index,
                    code,
                    stderr,
                } if call_index == call_idx => {
                    return Ok(RasterProcResponse {
                        exit_code: code,
                        stdout: String::new(),
                        stderr,
                    });
                }
                ProcScript::Halt {
                    call_index,
                    message,
                } if call_index == call_idx => {
                    return Err(CookError::Process(message));
                }
                _ => {}
            }
        }
        if request.program.contains("gdk-pixbuf-thumbnailer") {
            let src = PathBuf::from(&request.args[2]);
            let dst = PathBuf::from(&request.args[3]);
            let svg = String::from_utf8(self.fs.get_file(&src).unwrap()).unwrap();
            let w = extract_attr(&svg, "width").unwrap().parse::<u32>().unwrap();
            let h = extract_attr(&svg, "height")
                .unwrap()
                .parse::<u32>()
                .unwrap();
            self.fs.insert_file(dst, fake_png_dims(w, h));
        } else if request.program.contains("magick") || request.program.contains("convert") {
            if let Some(resize_idx) = request.args.iter().position(|a| a == "-resize") {
                let dims = request.args[resize_idx + 1].trim_end_matches('!');
                let (ws, hs) = dims.split_once('x').unwrap();
                let w = ws.parse::<u32>().unwrap();
                let h = hs.parse::<u32>().unwrap();
                let out_arg = request.args.last().unwrap();
                let out_path = PathBuf::from(out_arg.strip_prefix("PNG32:").unwrap_or(out_arg));
                self.fs.insert_file(out_path, fake_png_dims(w, h));
            } else if request.args.iter().any(|a| a == "-crop") {
                // Crop produces per-frame intermediates consumed only by the next GIF step.
            } else if request.args.iter().any(|a| a == "-layers") {
                let out_path = PathBuf::from(request.args.last().unwrap());
                self.fs
                    .insert_file(out_path, b"GIF89a\x80\x00\xb0\x00".to_vec());
            } else {
                return Err(CookError::Process(format!(
                    "unexpected rasterizer command: {} {:?}",
                    request.program, request.args
                )));
            }
        } else {
            return Err(CookError::Process(format!(
                "unexpected rasterizer program: {}",
                request.program
            )));
        }
        Ok(RasterProcResponse {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

fn extract_attr<'a>(svg: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = svg.find(&needle)? + needle.len();
    let end = svg[start..].find('"')?;
    Some(&svg[start..start + end])
}
