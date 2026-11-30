use super::{parse_root_args, CliError, RootParse};
use std::path::PathBuf;

pub(super) struct RustAstArgs {
    pub(super) root: Option<PathBuf>,
    format: String,
    min_lines: Option<usize>,
    max_lines: Option<usize>,
    spans: bool,
    all_files: bool,
}

pub(super) fn parse_rust_ast_args(
    rest: &[String],
    usage_str: &str,
) -> Result<Option<RustAstArgs>, CliError> {
    let mut min_lines = None;
    let mut max_lines = None;
    let mut spans = false;
    let mut all_files = false;
    let mut root_args = Vec::new();
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => return Ok(None),
            "--spans" => {
                spans = true;
                i += 1;
            }
            "--all-files" => {
                all_files = true;
                i += 1;
            }
            "--min-lines" | "--max-lines" => {
                let flag = rest[i].as_str();
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "{flag} requires a positive integer\n{usage_str}"
                    )));
                };
                let parsed: usize = val.parse().map_err(|_| {
                    CliError::Usage(format!(
                        "{flag} expects an integer, got {val:?}\n{usage_str}"
                    ))
                })?;
                if flag == "--min-lines" {
                    min_lines = Some(parsed);
                } else {
                    max_lines = Some(parsed);
                }
                i += 2;
            }
            _ => {
                root_args.push(rest[i].clone());
                i += 1;
            }
        }
    }

    match parse_root_args(&root_args, usage_str, true, false)? {
        RootParse::Help => Ok(None),
        RootParse::Parsed { root, format, .. } => Ok(Some(RustAstArgs {
            root,
            format,
            min_lines,
            max_lines,
            spans,
            all_files,
        })),
    }
}

fn is_source_file_for_line_check(rel_file: &str, all_files: bool) -> bool {
    all_files || rel_file.contains("/src/")
}

pub(super) fn run_rust_ast_report(
    graph: &forge_repo_tools::WorkspaceGraph,
    opts: &RustAstArgs,
) -> Result<i32, CliError> {
    if opts.min_lines.is_none() && opts.max_lines.is_none() && !opts.spans {
        if opts.format == "json" {
            println!(
                "{}",
                serde_json::to_string_pretty(graph).map_err(|e| e.to_string())?
            );
        } else {
            println!(
                "{} crates, {} modules, {} missing, {} orphans, {} parse errors",
                graph.crates.len(),
                graph.modules.len(),
                graph.missing_modules.len(),
                graph.orphans.len(),
                graph.errors.len()
            );
        }
        return Ok(0);
    }

    let threshold = opts
        .max_lines
        .map(|m| m.saturating_add(1))
        .or(opts.min_lines)
        .unwrap_or(0);

    let mut matching: Vec<(&str, usize)> = graph
        .file_lines
        .iter()
        .filter(|(file, &lines)| {
            is_source_file_for_line_check(file, opts.all_files) && lines >= threshold
        })
        .map(|(file, &lines)| (file.as_str(), lines))
        .collect();
    matching.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    if opts.format == "json" {
        let entries: Vec<serde_json::Value> = matching
            .iter()
            .map(|(file, lines)| {
                let mut obj = serde_json::json!({ "file": file, "lines": lines });
                if opts.spans {
                    let mods: Vec<_> = graph.modules.values().filter(|m| m.file == *file).collect();
                    obj["modules"] = serde_json::to_value(mods).unwrap_or(serde_json::Value::Null);
                }
                obj
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())?
        );
    } else {
        for (file, lines) in &matching {
            println!("{lines:>5}  {file}");
            if opts.spans {
                for m in graph.modules.values().filter(|m| m.file == *file) {
                    for it in &m.items {
                        let span = it.end_line.saturating_sub(it.line) + 1;
                        if span >= 20 {
                            println!(
                                "         item {} {} L{}..={} ({}L)",
                                it.kind, it.name, it.line, it.end_line, span
                            );
                        }
                    }
                    for imp in &m.impls {
                        let header = match &imp.trait_name {
                            Some(tr) => format!("impl {tr} for {}", imp.target),
                            None => format!("impl {}", imp.target),
                        };
                        let imp_span = imp.end_line.saturating_sub(imp.line) + 1;
                        println!(
                            "         {header} L{}..={} ({imp_span}L)",
                            imp.line, imp.end_line
                        );
                        for meth in &imp.methods {
                            let mspan = meth.end_line.saturating_sub(meth.line) + 1;
                            println!(
                                "           fn {} L{}..={} ({mspan}L)",
                                meth.name, meth.line, meth.end_line
                            );
                        }
                    }
                }
            }
        }
        if let Some(max) = opts.max_lines {
            println!(
                "rust-ast max-lines check (limit {max}): {} file(s) over limit",
                matching.len()
            );
        } else {
            println!("{} file(s) matching", matching.len());
        }
    }

    if let Some(_max) = opts.max_lines {
        if !matching.is_empty() {
            return Ok(1);
        }
    }
    Ok(0)
}
