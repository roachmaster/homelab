//! Run the separately leased external Git/CI delivery service backed by `forge-ci-service`.
use forge_work::publication::durable_files::{effective_uid, read_private};
use forge_work::publication::trusted_delivery::DeliveryConfig;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let publication = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--config") => false,
        Some("--publication-config") => true,
        _ => return Err("Expected --config PATH or --publication-config PATH".into()),
    };
    let config_path = PathBuf::from(args.next().ok_or("Missing configuration path")?);
    if args.next().is_some() {
        return Err("Unexpected argument after configuration path".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))
        .map_err(|_| "Cannot install stop handler")?;
    if publication {
        use forge_postgres::publication_composition::{
            create_publication_worker, load_publication_config,
        };
        let config = load_publication_config(&config_path)?;
        let mut worker = create_publication_worker(&config, stop.clone())?;
        run_queue(&stop, || worker.run_once(), "Native publication");
        return Ok(());
    }

    let bytes = read_private(&config_path, 65536, Some(effective_uid()))?;
    let doc =
        forge_ci_common::strict_json::strict_parse(&bytes).map_err(|_| "Invalid delivery JSON")?;
    let cfg = DeliveryConfig::parse(&doc).map_err(|e| e.to_string())?;
    let mut worker =
        forge_postgres::publication_composition::external_delivery_worker(cfg, stop.clone())?;
    run_queue(&stop, || worker.run_once(), "External delivery");
    Ok(())
}

fn run_queue<E>(stop: &AtomicBool, mut run_once: impl FnMut() -> Result<bool, E>, queue: &str) {
    while !stop.load(Ordering::SeqCst) {
        match run_once() {
            Ok(true) => continue,
            Ok(false) => (),
            Err(_) => eprintln!("{queue} action unavailable"),
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("External delivery: {e}");
            ExitCode::FAILURE
        }
    }
}
