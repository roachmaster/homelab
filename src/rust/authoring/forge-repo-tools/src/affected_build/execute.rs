use super::detect::{detect_ast_baseline_changed_files, detect_git_changes};
use super::options::str_list;
use super::schema::validate_graph_schema;
use super::select::{select_main_affected, select_one_hop_affected};
use super::{default_plan_output_path, AffectedOptions};
use crate::ast_graph::{build_compilation_graph, default_ast_output_path, write_ast_graph};
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::yaml_io::{dump_yaml, load_yaml_strict};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Outcome returned by `run_affected`.
#[derive(Clone, Debug)]
pub struct AffectedRunOutcome {
    pub exit_code: i32,
    pub plan_path: PathBuf,
    pub plan: Value,
    pub stdout_lines: Vec<String>,
    pub stderr_lines: Vec<String>,
}

fn cached_owners_match<F, P>(
    fs: &F,
    proc: &P,
    repo: &Path,
    graph: &Value,
) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let peers = crate::workspaces::peers(fs, proc, &repo.join("src/rust"))?;
    let mut seen = BTreeSet::new();
    for module in graph["modules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["kind"] == "rust_crate")
    {
        let Some(name) = module["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("crate:"))
        else {
            return Ok(false);
        };
        let manifest = module["workspace_manifest"]
            .as_str()
            .unwrap_or("src/rust/Cargo.toml");
        if !seen.insert(name) {
            return Ok(false);
        }
        match &peers {
            Some(index) if index.owner(name).ok() != Some(repo.join(manifest).as_path()) => {
                return Ok(false)
            }
            None if manifest != "src/rust/Cargo.toml" => return Ok(false),
            _ => {}
        }
    }
    Ok(peers
        .as_ref()
        .is_none_or(|index| seen.len() == index.members.len()))
}

/// Execute the full affected-build workflow through `IoClient` ports.
pub fn run_affected<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    opts: &AffectedOptions,
) -> Result<AffectedRunOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let main = opts.scope == "main";
    if main && (opts.mode != "build" || !opts.explicit_files.is_empty() || opts.allow_global) {
        return Err(RepoToolError::Config(
            "main selection requires build mode and the complete merge change set".into(),
        ));
    }
    if main && opts.base_ref != "HEAD^1..HEAD" {
        return Err(RepoToolError::Config(
            "main selection requires the first-parent merge range HEAD^1..HEAD".into(),
        ));
    }
    let ast_path = opts.ast_out.clone().unwrap_or_else(|| {
        let default = default_ast_output_path(repo_root);
        if main {
            default.with_file_name("main-compilation-graph.yaml")
        } else {
            default
        }
    });
    let plan_path = opts.plan_out.clone().unwrap_or_else(|| {
        let default = default_plan_output_path(repo_root);
        if main {
            default.with_file_name("main-affected-plan.yaml")
        } else {
            default
        }
    });

    let graph = if main {
        let graph = build_compilation_graph(fs, proc, repo_root)?;
        fs.execute(RepoFsRequest::WriteBytes {
            path: ast_path.clone(),
            bytes: dump_yaml(&graph)?.into_bytes(),
        })?;
        graph
    } else {
        let exists = matches!(
            fs.execute(RepoFsRequest::IsFile(ast_path.clone()))?,
            RepoFsResponse::Bool(true)
        );
        if opts.refresh_ast || !exists {
            write_ast_graph(fs, proc, repo_root, Some(&ast_path))?;
        }
        let ast_bytes = match fs.execute(RepoFsRequest::ReadBytes(ast_path.clone()))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let cached = load_yaml_strict(&String::from_utf8_lossy(&ast_bytes))?;
        if !opts.refresh_ast && exists && !cached_owners_match(fs, proc, repo_root, &cached)? {
            write_ast_graph(fs, proc, repo_root, Some(&ast_path))?;
            let RepoFsResponse::Bytes(bytes) =
                fs.execute(RepoFsRequest::ReadBytes(ast_path.clone()))?
            else {
                return Err(RepoToolError::Io("unexpected AST read".into()));
            };
            load_yaml_strict(&String::from_utf8_lossy(&bytes))?
        } else {
            cached
        }
    };
    validate_graph_schema(&graph, &ast_path.to_string_lossy())?;

    let mut baseline_graph: Option<Value> = None;
    let changed_files = if !opts.explicit_files.is_empty() {
        opts.explicit_files
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else if let Some(bpath) = &opts.ast_baseline {
        let bbytes = match fs.execute(RepoFsRequest::ReadBytes(bpath.clone()))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let bg = load_yaml_strict(&String::from_utf8_lossy(&bbytes))?;
        validate_graph_schema(&bg, &format!("AST_BASELINE ({})", bpath.display()))?;
        let cf = detect_ast_baseline_changed_files(&bg, &graph)?;
        baseline_graph = Some(bg);
        if main {
            detect_git_changes(proc, repo_root, &opts.base_ref)?.0
        } else {
            cf
        }
    } else {
        detect_git_changes(proc, repo_root, &opts.base_ref)?.0
    };

    let plan = if main {
        select_main_affected(&graph, &changed_files, baseline_graph.as_ref(), repo_root)?
    } else {
        select_one_hop_affected(
            &graph,
            &changed_files,
            baseline_graph.as_ref(),
            &opts.mode,
            &opts.scope,
            opts.include_dev,
            repo_root,
        )?
    };

    let plan_yaml = dump_yaml(&plan)?;
    fs.execute(RepoFsRequest::WriteBytes {
        path: plan_path.clone(),
        bytes: plan_yaml.clone().into_bytes(),
    })?;

    let mut stdout_lines = Vec::new();
    let mut stderr_lines = Vec::new();

    if opts.mode == "check-portal-ui" {
        let affected = plan["portal_ui_affected"].as_bool().unwrap_or(true);
        stdout_lines.push(format!(
            "PORTAL_UI_AFFECTED={}",
            if affected { 1 } else { 0 }
        ));
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    if main {
        let selected = str_list(&plan["selected_rust_crates"]);
        let roots = str_list(&plan["root_crate_changes"]);
        stdout_lines.push(format!(
            "affected-main: crates={selected:?} root_changes={roots:?}"
        ));
    }
    let changed_mods = str_list(&plan["changed_modules"]);
    let deleted_mods = str_list(&plan["deleted_modules"]);
    let direct_deps = str_list(&plan["direct_dependents"]);
    let skipped_trans = str_list(&plan["skipped_transitive"]);
    stdout_lines.push(format!(
        "affected-{}: scope={} changed={} deleted={} direct_1hop={} skipped_transitive={} plan={}",
        opts.mode,
        opts.scope,
        changed_mods.len(),
        deleted_mods.len(),
        direct_deps.len(),
        skipped_trans.len(),
        plan_path.display()
    ));
    if !changed_mods.is_empty() {
        stdout_lines.push(format!("  CHANGED: {}", changed_mods.join(", ")));
    }
    if !deleted_mods.is_empty() {
        stdout_lines.push(format!("  DELETED_MODULES: {}", deleted_mods.join(", ")));
    }
    if !direct_deps.is_empty() {
        stdout_lines.push(format!("  DIRECT_1HOP: {}", direct_deps.join(", ")));
    }
    if !skipped_trans.is_empty() {
        stdout_lines.push(format!(
            "  SKIPPED_TRANSITIVE: {}",
            skipped_trans.join(", ")
        ));
    }

    if plan["incomplete_graph"].as_bool().unwrap_or(false) {
        let reasons = str_list(&plan["graph_incomplete_reasons"]);
        let reason_str = if reasons.is_empty() {
            "complete=false".to_string()
        } else {
            reasons.join(", ")
        };
        stderr_lines.push(if main {
            format!("REFUSED: main dependency graph is incomplete ({reason_str}).")
        } else {
            format!("REFUSED: AST graph is incomplete ({reason_str}). Partial 1-hop selection cannot guarantee soundness; run `make ci`.")
        });
        if opts.dry_run {
            stdout_lines.push(plan_yaml);
        }
        return Ok(AffectedRunOutcome {
            exit_code: 3,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    if plan["unmapped_invalidation"].as_bool().unwrap_or(false) {
        let unmapped = str_list(&plan["unmapped_files"]);
        stderr_lines.push(format!(
            "REFUSED: Unmapped changed file(s) outside the AST dependency graph ({}). Never skipping unknown input; run `make ci` for authoritative verification.",
            unmapped.join(", ")
        ));
        if opts.dry_run {
            stdout_lines.push(plan_yaml);
        }
        return Ok(AffectedRunOutcome {
            exit_code: 3,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    let commands = plan["commands"].as_array().cloned().unwrap_or_default();
    if plan["global_invalidation"].as_bool().unwrap_or(false) {
        let globals = str_list(&plan["global_files"]);
        let changed = globals.join(", ");
        stderr_lines.push(if main {
            format!("Global manifest/build file(s) changed ({changed}). Main requires a declared root change before expanding to the whole workspace.")
        } else {
            format!("WARNING: Global manifest/build file(s) changed ({changed}). A 1-hop partial rebuild cannot guarantee full-graph soundness; run `make ci` for authoritative verification.")
        });
        let root_rebuild = main && !str_list(&plan["root_crate_changes"]).is_empty();
        if (!opts.allow_global && !root_rebuild) || commands.is_empty() {
            if opts.dry_run {
                stdout_lines.push(plan_yaml);
            }
            return Ok(AffectedRunOutcome {
                exit_code: 3,
                plan_path,
                plan,
                stdout_lines,
                stderr_lines,
            });
        }
    }

    if opts.dry_run {
        stdout_lines.push(plan_yaml);
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    if commands.is_empty() {
        stdout_lines.push(format!(
            "affected-{}: no affected build/test targets — nothing to run.",
            opts.mode
        ));
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    for step in &commands {
        let argv = str_list(&step["argv"]);
        if argv.is_empty() {
            continue;
        }
        let cwd = step
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| repo_root.to_path_buf());
        let mut req = RepoProcRequest::captured(&argv[0], argv[1..].to_vec());
        req.cwd = Some(cwd);
        req.inherit_stdio = true;
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Ok(AffectedRunOutcome {
                exit_code: if resp.exit_code > 0 {
                    resp.exit_code
                } else {
                    1
                },
                plan_path,
                plan,
                stdout_lines,
                stderr_lines,
            });
        }
    }

    Ok(AffectedRunOutcome {
        exit_code: 0,
        plan_path,
        plan,
        stdout_lines,
        stderr_lines,
    })
}

/// Inspect a written `affected-plan.yaml` after exit code 3 in CI (`pr-fast-gate`):
/// returns `3` on incomplete AST graphs, `4` when global or unmapped invalidation
/// requires running the full branch pipeline, and `0` only when no invalidation applies.
pub fn check_affected_plan_deferral<F>(
    fs: &F,
    plan_path: &Path,
    mode: &str,
) -> Result<(i32, String), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let bytes = match fs.execute(RepoFsRequest::ReadBytes(plan_path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => b,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let plan = load_yaml_strict(&String::from_utf8_lossy(&bytes))?;
    if plan.get("incomplete_graph").and_then(Value::as_bool) == Some(true) {
        let reasons = plan
            .get("graph_incomplete_reasons")
            .cloned()
            .unwrap_or(Value::Null);
        return Ok((
            3,
            format!("FAIL: {mode} refused due to incomplete AST graph: {reasons}"),
        ));
    }
    let reasons = plan
        .get("invalidation_reasons")
        .cloned()
        .unwrap_or(Value::Null);
    let globals = plan.get("global_files").cloned().unwrap_or(Value::Null);
    let unmapped = plan.get("unmapped_files").cloned().unwrap_or(Value::Null);
    let non_empty_list = |v: &Value| v.as_array().is_some_and(|arr| !arr.is_empty());
    let needs_full_fallback = plan.get("global_invalidation").and_then(Value::as_bool)
        == Some(true)
        || plan.get("unmapped_invalidation").and_then(Value::as_bool) == Some(true)
        || non_empty_list(&reasons)
        || non_empty_list(&globals)
        || non_empty_list(&unmapped);
    if needs_full_fallback {
        return Ok((
            4,
            format!(
                "FALLBACK: {mode} requires full branch pipeline (reasons={reasons}, global={globals}, unmapped={unmapped})."
            ),
        ));
    }
    Ok((
        0,
        format!("OK: {mode} plan has no graph incompleteness or invalidation."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::MemoryRepoFs;

    #[test]
    fn affected_plan_deferral_distinguishes_clean_fallback_and_incomplete() {
        let fs = MemoryRepoFs::new();
        fs.seed(
            "/p/global.yaml",
            "incomplete_graph: false\nglobal_invalidation: true\nglobal_files: [Makefile]\n",
        );
        fs.seed(
            "/p/unmapped.yaml",
            "incomplete_graph: false\nunmapped_invalidation: true\nunmapped_files: [.github/workflows/rust.yml]\n",
        );
        fs.seed(
            "/p/incomplete.yaml",
            "incomplete_graph: true\ngraph_incomplete_reasons: [parse_error]\n",
        );
        fs.seed(
            "/p/clean.yaml",
            "incomplete_graph: false\nglobal_invalidation: false\nunmapped_invalidation: false\n",
        );

        assert_eq!(
            check_affected_plan_deferral(&fs, Path::new("/p/global.yaml"), "build")
                .unwrap()
                .0,
            4
        );
        assert_eq!(
            check_affected_plan_deferral(&fs, Path::new("/p/unmapped.yaml"), "test")
                .unwrap()
                .0,
            4
        );
        assert_eq!(
            check_affected_plan_deferral(&fs, Path::new("/p/incomplete.yaml"), "build")
                .unwrap()
                .0,
            3
        );
        assert_eq!(
            check_affected_plan_deferral(&fs, Path::new("/p/clean.yaml"), "build")
                .unwrap()
                .0,
            0
        );
    }
}
