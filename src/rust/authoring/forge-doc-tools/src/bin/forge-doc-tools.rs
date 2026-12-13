//! Thin CLI entry point for `forge-doc-tools` (`mermaid-render`, `export-captures`).

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_doc_tools::{register_doc_tools, DocToolsConfig, MermaidRenderOptions, ProposalKind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

fn today_utc_iso() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!(
            "Usage:\n  forge-doc-tools mermaid-render [--check] [--renderer PATH] [--png-dir DIR] [--root DIR]\n  forge-doc-tools export-captures <PASSED_QA_RUN_DIR> [--repo-root DIR] [--reviewed-on YYYY-MM-DD]\n  forge-doc-tools k3s-capture --kubeconfig FILE --output REPORT.json\n  forge-doc-tools k3s-diagram REPORT.json OUTPUT.svg\n  forge-doc-tools k3s-components REPORT.json OUTPUT.svg\n  forge-doc-tools k3s-dag REPORT.json TOPOLOGY.json OUTPUT.svg\n  forge-doc-tools wireframes [--output-dir DIR] [--svg-only]\n  forge-doc-tools proposal-pdf <forge-ide-ui|remote-ide> [--output FILE] [--repo-root DIR] [--no-inkscape]"
        );
        return Ok(());
    }

    let sub = args.remove(0);
    match sub.as_str() {
        "mermaid-render" => {
            let mut check_only = false;
            let mut renderer = std::env::var("MMDR").unwrap_or_else(|_| "mmdr".to_string());
            let mut png_dir: Option<PathBuf> = None;
            let mut root = PathBuf::from("docs/diagrams/mermaid");
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--check" => {
                        check_only = true;
                        i += 1;
                    }
                    "--renderer" => {
                        renderer = args
                            .get(i + 1)
                            .ok_or("--renderer requires a value")?
                            .clone();
                        i += 2;
                    }
                    "--png-dir" => {
                        png_dir = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--png-dir requires a value")?,
                        ));
                        i += 2;
                    }
                    "--root" => {
                        root = PathBuf::from(args.get(i + 1).ok_or("--root requires a value")?);
                        i += 2;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let config = DocToolsConfig {
                repo_root: PathBuf::from("."),
                mermaid_renderer: renderer.clone(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let svc = singleton.acquire().map_err(|e| e.to_string())?;

            let mut opts = MermaidRenderOptions::default_for_root(root, renderer);
            opts.check_only = check_only;
            opts.png_dir = png_dir;
            let report = svc.render_mermaid(&opts).map_err(|e| e.to_string())?;
            if report.check_only {
                println!(
                    "PASS: {} SVGs and their source/config/tool hash manifest match",
                    report.count
                );
            } else {
                println!(
                    "Rendered {} local SVGs and hash manifest; visual review still required",
                    report.count
                );
            }
        }
        "export-captures" => {
            if args.is_empty() {
                return Err(
                    "usage: forge-doc-tools export-captures PASSED_QA_RUN_DIRECTORY".into(),
                );
            }
            let run_dir = PathBuf::from(args.remove(0));
            let mut repo_root = PathBuf::from(".");
            let mut reviewed_on = today_utc_iso();
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--repo-root" => {
                        repo_root =
                            PathBuf::from(args.get(i + 1).ok_or("--repo-root requires a value")?);
                        i += 2;
                    }
                    "--reviewed-on" => {
                        reviewed_on = args
                            .get(i + 1)
                            .ok_or("--reviewed-on requires a value")?
                            .clone();
                        i += 2;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let config = DocToolsConfig {
                repo_root,
                mermaid_renderer: "mmdr".to_string(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let svc = singleton.acquire().map_err(|e| e.to_string())?;
            let report = svc
                .export_captures(&run_dir, &reviewed_on)
                .map_err(|e| e.to_string())?;
            println!(
                "Exported {} reviewed fixture captures",
                report.captures.len()
            );
        }
        "k3s-capture" => {
            let mut kubeconfig: Option<PathBuf> = None;
            let mut output: Option<PathBuf> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--kubeconfig" => {
                        kubeconfig = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--kubeconfig requires a value")?,
                        ));
                        i += 2;
                    }
                    arg if arg.starts_with("--kubeconfig=") => {
                        kubeconfig = Some(PathBuf::from(&arg["--kubeconfig=".len()..]));
                        i += 1;
                    }
                    "--output" => {
                        output = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--output requires a value")?,
                        ));
                        i += 2;
                    }
                    arg if arg.starts_with("--output=") => {
                        output = Some(PathBuf::from(&arg["--output=".len()..]));
                        i += 1;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let (Some(kubeconfig), Some(output)) = (kubeconfig, output) else {
                return Err(
                    "usage: forge-doc-tools k3s-capture --kubeconfig FILE --output REPORT.json"
                        .into(),
                );
            };
            let config = DocToolsConfig {
                repo_root: PathBuf::from("."),
                mermaid_renderer: "mmdr".to_string(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let service = singleton.acquire().map_err(|e| e.to_string())?;
            service
                .capture_k3s_report(&kubeconfig, &output)
                .map_err(|e| e.to_string())?;
        }
        "k3s-diagram" | "k3s-components" | "k3s-dag" => {
            let (report, topology, output) = match (sub.as_str(), args.as_slice()) {
                ("k3s-dag", [report, topology, output]) => (report, Some(topology), output),
                ("k3s-dag", _) => {
                    return Err(
                        "usage: forge-doc-tools k3s-dag REPORT.json TOPOLOGY.json OUTPUT.svg"
                            .into(),
                    )
                }
                (_, [report, output]) => (report, None, output),
                _ => {
                    return Err(format!(
                        "usage: forge-doc-tools {sub} REPORT.json OUTPUT.svg"
                    ))
                }
            };
            let config = DocToolsConfig {
                repo_root: PathBuf::from("."),
                mermaid_renderer: "mmdr".to_string(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let service = singleton.acquire().map_err(|e| e.to_string())?;
            let result = if let Some(topology) = topology {
                service.render_k3s_dag(report.as_ref(), topology.as_ref(), output.as_ref())
            } else if sub == "k3s-components" {
                service.render_k3s_components(report.as_ref(), output.as_ref())
            } else {
                service.render_k3s_diagram(report.as_ref(), output.as_ref())
            };
            result.map_err(|e| e.to_string())?;
        }
        "wireframes" => {
            let mut output_dir = PathBuf::from("docs/design/forge-ide-wireframes");
            let mut render_pngs = true;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--output-dir" => {
                        output_dir =
                            PathBuf::from(args.get(i + 1).ok_or("--output-dir requires a value")?);
                        i += 2;
                    }
                    "--svg-only" => {
                        render_pngs = false;
                        i += 1;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let config = DocToolsConfig {
                repo_root: PathBuf::from("."),
                mermaid_renderer: "mmdr".to_string(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let svc = singleton.acquire().map_err(|e| e.to_string())?;
            let records = svc
                .build_wireframes(&output_dir, render_pngs)
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?
            );
        }
        "proposal-pdf" => {
            if args.is_empty() {
                return Err(
                    "usage: forge-doc-tools proposal-pdf <forge-ide-ui|remote-ide> [--output FILE] [--repo-root DIR] [--no-inkscape]".into(),
                );
            }
            let kind = ProposalKind::from_name(&args.remove(0)).map_err(|e| e.to_string())?;
            let mut output: Option<PathBuf> = None;
            let mut repo_root = PathBuf::from(".");
            let mut export_diagrams = true;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--output" => {
                        output = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--output requires a value")?,
                        ));
                        i += 2;
                    }
                    "--repo-root" => {
                        repo_root =
                            PathBuf::from(args.get(i + 1).ok_or("--repo-root requires a value")?);
                        i += 2;
                    }
                    "--no-inkscape" => {
                        export_diagrams = false;
                        i += 1;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let config = DocToolsConfig {
                repo_root,
                mermaid_renderer: "mmdr".to_string(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools(config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), factories) = frozen.into_factories();
            let singleton = factories
                .service
                .into_singleton()
                .map_err(|e| e.to_string())?;
            let svc = singleton.acquire().map_err(|e| e.to_string())?;
            let report = svc
                .build_proposal_pdf(kind, output.as_deref(), export_diagrams)
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        }
        other => return Err(format!("unknown subcommand: {other}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-doc-tools: {err}");
            ExitCode::from(1)
        }
    }
}
