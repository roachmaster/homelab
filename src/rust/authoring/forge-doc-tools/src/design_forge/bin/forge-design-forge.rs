//! Thin CLI entry point for `forge-design-forge` (`assemble`, `generate`, `repair`).

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_doc_tools::design_forge::{
    approx_tokens, register_design_forge, DesignForgeConfig, DesignForgeError,
};
use std::path::PathBuf;
use std::process::ExitCode;

fn parse_flag(args: &mut Vec<String>, name: &str, default: PathBuf) -> Result<PathBuf, String> {
    if let Some(pos) = args.iter().position(|a| a == name) {
        if pos + 1 >= args.len() {
            return Err(format!("{name} requires a value"));
        }
        let value = args[pos + 1].clone();
        args.drain(pos..=pos + 1);
        Ok(PathBuf::from(value))
    } else {
        Ok(default)
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!(
            "Usage:\n  forge-design-forge assemble <target> [--store DIR]\n  forge-design-forge generate [--store DIR] [--out DIR] <target>...\n  forge-design-forge repair [--store DIR] [--out DIR] <target> <errors_file>"
        );
        return Ok(());
    }

    let subcommand = args.remove(0);
    let store_dir = parse_flag(
        &mut args,
        "--store",
        PathBuf::from("src/resources/tools/design-forge/design"),
    )?;
    let out_dir = parse_flag(
        &mut args,
        "--out",
        PathBuf::from("src/resources/tools/design-forge/out"),
    )?;

    let mut config = DesignForgeConfig::default();
    if let Ok(raw) = std::env::var("DF_MAX_TOKENS") {
        config.max_tokens = raw
            .parse::<usize>()
            .map_err(|_| format!("invalid DF_MAX_TOKENS: {raw}"))?;
    }

    let frozen = Registry::new()
        .register(register_design_forge(config).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let provider = factories
        .service
        .into_singleton()
        .map_err(|e: DesignForgeError| e.to_string())?;
    let service = provider.acquire().map_err(|e| e.to_string())?;

    match subcommand.as_str() {
        "assemble" => {
            let target = args
                .first()
                .ok_or_else(|| "assemble requires <target>".to_string())?;
            let packet = service
                .assemble(&store_dir, target)
                .map_err(|e| e.to_string())?;
            print!("{packet}");
            eprintln!("--- approx tokens: {} ---", approx_tokens(&packet));
        }
        "generate" => {
            let report = service
                .generate(&store_dir, &out_dir, &args)
                .map_err(|e| e.to_string())?;
            for item in report.items {
                if let Some(reason) = item.blocked_reason {
                    println!(
                        "{}: BLOCKED ({reason}) - surfaced, not retried further; see out/llm-log.jsonl",
                        item.target
                    );
                } else {
                    println!(
                        "{}: wrote {} ({} lines, packet ~{} tokens) {}",
                        item.target, item.file, item.lines, item.approx_packet_tokens, item.note
                    );
                    if item.over_unit_cap {
                        eprintln!(
                            "WARNING: {} is {} lines - over the ~90-line generation-unit cap. Split this card into submodules before building on it.",
                            item.file, item.lines
                        );
                    }
                }
            }
        }
        "repair" => {
            if args.len() < 2 {
                return Err("repair requires <target> <errors_file>".into());
            }
            let report = service
                .repair(&store_dir, &out_dir, &args[0], &PathBuf::from(&args[1]))
                .map_err(|e| e.to_string())?;
            println!("{}: repaired ({} lines)", report.target, report.lines);
        }
        other => return Err(format!("unknown subcommand: {other}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-design-forge: {err}");
            ExitCode::from(1)
        }
    }
}
