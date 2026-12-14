use super::parser::parse_rust_source;
use super::{MissingModuleInfo, ModuleInfo, ParsedFile, WorkspaceGraph, SKIP_DIRS, STD_ROOTS};
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

#[derive(serde::Deserialize)]
struct Manifest {
    package: Option<Package>,
    lib: Option<Target>,
    #[serde(default)]
    bin: Vec<Target>,
    #[serde(default)]
    test: Vec<Target>,
    #[serde(default)]
    bench: Vec<Target>,
    #[serde(default)]
    example: Vec<Target>,
}

#[derive(serde::Deserialize)]
struct Package {
    name: String,
}

#[derive(serde::Deserialize)]
struct Target {
    name: Option<String>,
    path: Option<PathBuf>,
}

impl Manifest {
    fn explicit_roots(&self, crate_name: &str, dir: &Path) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        if let Some(path) = self.lib.as_ref().and_then(|lib| lib.path.as_ref()) {
            roots.push((crate_name.to_owned(), normalize_path(&dir.join(path))));
        }
        for (kind, targets) in [
            ("bin", &self.bin),
            ("tests", &self.test),
            ("examples", &self.example),
            ("benches", &self.bench),
        ] {
            for target in targets {
                if let (Some(name), Some(path)) = (&target.name, &target.path) {
                    roots.push((
                        format!("{crate_name}::{kind}::{name}"),
                        normalize_path(&dir.join(path)),
                    ));
                }
            }
        }
        roots
    }
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn module_dir_of_file(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if matches!(name, "lib.rs" | "main.rs" | "mod.rs") {
        parent.to_path_buf()
    } else {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        parent.join(stem)
    }
}

pub(crate) fn resolve_mod_file<F>(
    fs: &F,
    decl_dir: &Path,
    file_dir: &Path,
    name: &str,
    path_override: Option<&str>,
) -> Result<Option<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    if let Some(rel) = path_override {
        let candidate = normalize_path(&file_dir.join(rel));
        if is_file(fs, &candidate)? {
            return Ok(Some(candidate));
        }
        let with_rs = candidate.with_extension("rs");
        if is_file(fs, &with_rs)? {
            return Ok(Some(with_rs));
        }
        let as_mod = candidate.join("mod.rs");
        if is_file(fs, &as_mod)? {
            return Ok(Some(as_mod));
        }
        return Ok(None);
    }
    let direct = normalize_path(&decl_dir.join(format!("{name}.rs")));
    if is_file(fs, &direct)? {
        return Ok(Some(direct));
    }
    let nested = normalize_path(&decl_dir.join(name).join("mod.rs"));
    if is_file(fs, &nested)? {
        return Ok(Some(nested));
    }
    Ok(None)
}

/// Build the full Rust workspace module graph over an injected `RepoFsClient`.
pub fn build_workspace_graph<F>(fs: &F, rust_root: &Path) -> Result<WorkspaceGraph, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let skip: Vec<String> = SKIP_DIRS.iter().map(|s| (*s).to_string()).collect();
    let all_files = match fs.execute(RepoFsRequest::WalkFiles {
        root: rust_root.to_path_buf(),
        skip_dirs: skip,
    })? {
        RepoFsResponse::Paths(p) => p,
        _ => return Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    };

    let all_normalized_files: BTreeSet<PathBuf> =
        all_files.iter().map(|p| normalize_path(p)).collect();
    let mut crate_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut explicit_roots = BTreeMap::new();
    let mut all_rs_files: BTreeSet<PathBuf> = BTreeSet::new();
    for path in &all_files {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name == "Cargo.toml" {
            let text = read_text(fs, path)?;
            let manifest: Manifest = toml::from_str(&text).map_err(|err| {
                RepoToolError::Parse(format!("invalid manifest {}: {err}", path.display()))
            })?;
            if let (Some(package), Some(parent)) = (manifest.package.as_ref(), path.parent()) {
                let crate_name = package.name.replace('-', "_");
                explicit_roots.insert(
                    crate_name.clone(),
                    manifest.explicit_roots(&crate_name, parent),
                );
                crate_dirs.insert(crate_name, parent.to_path_buf());
            }
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            all_rs_files.insert(normalize_path(path));
        }
    }

    let mut graph = WorkspaceGraph {
        crates: crate_dirs.keys().cloned().collect(),
        package_dirs: crate_dirs
            .iter()
            .map(|(name, dir)| (dir.clone(), name.clone()))
            .collect(),
        ..WorkspaceGraph::default()
    };
    let mut visited_files: BTreeSet<PathBuf> = BTreeSet::new();

    for (crate_name, crate_dir) in &crate_dirs {
        let mut roots: Vec<(String, PathBuf)> = Vec::new();
        let lib = crate_dir.join("src/lib.rs");
        if is_file(fs, &lib)? {
            roots.push((crate_name.clone(), lib));
        }
        let main_rs = crate_dir.join("src/main.rs");
        if is_file(fs, &main_rs)? {
            roots.push((format!("{crate_name}::bin"), main_rs));
        }
        let build_rs = crate_dir.join("build.rs");
        if is_file(fs, &build_rs)? {
            roots.push((format!("{crate_name}::build"), build_rs));
        }
        for (sub_dir, prefix) in [
            ("src/bin", "bin"),
            ("tests", "tests"),
            ("examples", "examples"),
            ("benches", "benches"),
        ] {
            let dir = crate_dir.join(sub_dir);
            if is_dir(fs, &dir)? {
                for entry in list_dir(fs, &dir)? {
                    let p = dir.join(&entry);
                    if entry.ends_with(".rs") && is_file(fs, &p)? {
                        let stem = entry.strip_suffix(".rs").unwrap_or(&entry);
                        roots.push((format!("{crate_name}::{prefix}::{stem}"), p));
                    } else if is_dir(fs, &p)? {
                        let main_in_dir = p.join("main.rs");
                        if is_file(fs, &main_in_dir)? {
                            roots.push((format!("{crate_name}::{prefix}::{entry}"), main_in_dir));
                        }
                    }
                }
            }
        }

        for (name, path) in explicit_roots.remove(crate_name).unwrap_or_default() {
            // Explicit targets can name a conventional entry point or relocate it.
            if roots.iter().any(|(_, old_path)| old_path == &path) {
                continue;
            }
            roots.retain(|(old_name, _)| old_name != &name);
            roots.push((name, path));
        }
        for (root_mod, root_file) in roots {
            visit_file_module(
                fs,
                rust_root,
                crate_name,
                &root_mod,
                &root_mod,
                &root_file,
                true,
                &mut visited_files,
                &mut graph,
            )?;
        }
    }

    // Populate import kind/target fields.
    let crate_set: BTreeSet<String> = graph.crates.iter().cloned().collect();
    let known_modules: BTreeSet<String> = graph.modules.keys().cloned().collect();
    for mod_info in graph.modules.values_mut() {
        let from_segments: Vec<&str> = mod_info.path.split("::").collect();
        let root_segments: Vec<&str> = mod_info.root.split("::").collect();
        for imp in &mut mod_info.imports {
            let (target, kind) = classify_import(
                &imp.path,
                &from_segments,
                &root_segments,
                &crate_set,
                &known_modules,
            );
            imp.target = target;
            imp.kind = kind;
        }
    }

    // Identify orphan .rs files (files not belonging to any visited module tree, excluding nested crate subtrees
    // and generic trybuild compiler UI fixture files paired with .stderr/.stdout snapshots under tests/<subdir>/).
    let crate_root_dirs: Vec<&PathBuf> = crate_dirs.values().collect();
    for rs_file in &all_rs_files {
        if visited_files.contains(rs_file) {
            continue;
        }
        // Only report files inside known crate directories (matching rust_ast.py).
        let Some(owner_crate_dir) = crate_root_dirs.iter().find(|cd| rs_file.starts_with(cd))
        else {
            continue;
        };
        let tests_root = owner_crate_dir.join("tests");
        let is_trybuild_fixture = rs_file.starts_with(&tests_root)
            && rs_file.parent() != Some(tests_root.as_path())
            && (all_normalized_files.contains(&rs_file.with_extension("stderr"))
                || all_normalized_files.contains(&rs_file.with_extension("stdout")));
        if is_trybuild_fixture {
            continue;
        }
        let rel = rs_file
            .strip_prefix(rust_root)
            .unwrap_or(rs_file)
            .to_string_lossy()
            .replace('\\', "/");
        graph.orphans.push(rel);
    }
    graph.orphans.sort();

    Ok(graph)
}

#[allow(clippy::too_many_arguments)]
fn visit_file_module<F>(
    fs: &F,
    rust_root: &Path,
    crate_name: &str,
    root_mod: &str,
    mod_path: &str,
    file_path: &Path,
    is_crate_root: bool,
    visited_files: &mut BTreeSet<PathBuf>,
    graph: &mut WorkspaceGraph,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let norm = normalize_path(file_path);
    visited_files.insert(norm.clone());
    let rel_file = norm
        .strip_prefix(rust_root)
        .unwrap_or(&norm)
        .to_string_lossy()
        .replace('\\', "/");
    let source = read_text(fs, &norm)?;
    let parsed = parse_rust_source(&source, &rel_file);
    let file_dir = norm
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mod_dir = if is_crate_root {
        file_dir.clone()
    } else {
        module_dir_of_file(&norm)
    };
    insert_parsed_module(
        fs,
        rust_root,
        crate_name,
        root_mod,
        mod_path,
        &rel_file,
        &file_dir,
        &mod_dir,
        parsed,
        visited_files,
        graph,
    )
}

#[allow(clippy::too_many_arguments)]
fn insert_parsed_module<F>(
    fs: &F,
    rust_root: &Path,
    crate_name: &str,
    root_mod: &str,
    mod_path: &str,
    rel_file: &str,
    file_dir: &Path,
    mod_dir: &Path,
    mut parsed: ParsedFile,
    visited_files: &mut BTreeSet<PathBuf>,
    graph: &mut WorkspaceGraph,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    graph.errors.append(&mut parsed.errors);
    graph
        .file_lines
        .entry(rel_file.to_string())
        .or_insert(parsed.line_count);

    for inc in &parsed.includes {
        visited_files.insert(normalize_path(&file_dir.join(inc)));
    }

    for decl in &mut parsed.mods {
        decl.declared = format!("{mod_path}::{}", decl.name);
    }

    let mods_snapshot = parsed.mods.clone();
    let inline_mods = std::mem::take(&mut parsed.inline_modules);

    graph.modules.insert(
        mod_path.to_string(),
        ModuleInfo {
            path: mod_path.to_string(),
            crate_name: crate_name.to_string(),
            root: root_mod.to_string(),
            file: rel_file.to_string(),
            line_count: parsed.line_count,
            items: parsed.items,
            impls: parsed.impls,
            imports: parsed.imports,
            mods: parsed.mods,
            macros: parsed.macros,
        },
    );

    // Process out-of-line `mod foo;` declarations.
    for decl in &mods_snapshot {
        if decl.inline {
            continue;
        }
        let child_mod = format!("{mod_path}::{}", decl.name);
        if let Some(found_file) = resolve_mod_file(
            fs,
            mod_dir,
            file_dir,
            &decl.name,
            decl.path_override.as_deref(),
        )? {
            visit_file_module(
                fs,
                rust_root,
                crate_name,
                root_mod,
                &child_mod,
                &found_file,
                false,
                visited_files,
                graph,
            )?;
        } else {
            graph.missing_modules.push(MissingModuleInfo {
                module: mod_path.to_string(),
                name: decl.name.clone(),
                file: rel_file.to_string(),
                line: decl.line,
                cfg: decl.cfg.clone(),
            });
        }
    }

    // Process inline `mod foo { ... }` blocks.
    for inline_mod in inline_mods {
        let child_mod = format!("{mod_path}::{}", inline_mod.name);
        let child_dir = if let Some(rel) = &inline_mod.path_override {
            normalize_path(&file_dir.join(rel))
        } else {
            mod_dir.join(&inline_mod.name)
        };
        insert_parsed_module(
            fs,
            rust_root,
            crate_name,
            root_mod,
            &child_mod,
            rel_file,
            file_dir,
            &child_dir,
            inline_mod.body,
            visited_files,
            graph,
        )?;
    }

    Ok(())
}

fn walk_up(segments: &[String], modules: &BTreeSet<String>) -> String {
    for cut in (1..=segments.len()).rev() {
        let candidate = segments[..cut].join("::");
        if modules.contains(&candidate) {
            return candidate;
        }
    }
    segments.join("::")
}

fn classify_import(
    path: &[String],
    from_module: &[&str],
    root_module: &[&str],
    crates: &BTreeSet<String>,
    modules: &BTreeSet<String>,
) -> (String, String) {
    if path.is_empty() {
        return (String::new(), "external".into());
    }
    let head = path[0].as_str();
    if STD_ROOTS.contains(&head) {
        return (path.join("::"), "std".into());
    }
    if head == "crate" || head.is_empty() {
        let mut full: Vec<String> = root_module.iter().map(|s| (*s).to_string()).collect();
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    if head == "self" {
        let mut full: Vec<String> = from_module.iter().map(|s| (*s).to_string()).collect();
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    if head == "super" {
        let ups = path.iter().take_while(|s| s.as_str() == "super").count();
        let keep = from_module.len().saturating_sub(ups);
        let mut full: Vec<String> = from_module[..keep]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        full.extend(
            path[ups..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    let norm_head = head.replace('-', "_");
    if crates.contains(&norm_head) {
        let mut full = vec![norm_head];
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "crate".into());
    }
    let mut sub_candidate: Vec<String> = from_module.iter().map(|s| (*s).to_string()).collect();
    sub_candidate.push(head.to_string());
    if modules.contains(&sub_candidate.join("::")) {
        sub_candidate.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&sub_candidate, modules), "internal".into());
    }
    (path.join("::"), "external".into())
}

fn read_text<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

fn is_file<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsFile(path.to_path_buf()))? {
        RepoFsResponse::Bool(v) => Ok(v),
        _ => Err(RepoToolError::Io("unexpected IsFile response".into())),
    }
}

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path.to_path_buf()))? {
        RepoFsResponse::Bool(v) => Ok(v),
        _ => Err(RepoToolError::Io("unexpected IsDir response".into())),
    }
}

fn list_dir<F>(fs: &F, path: &Path) -> Result<Vec<String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ListDir(path.to_path_buf()))? {
        RepoFsResponse::Entries(e) => Ok(e),
        _ => Err(RepoToolError::Io("unexpected ListDir response".into())),
    }
}
