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
    let mut config_path = None;
    while let Some(flag) = args.next() {
        let slot = match flag.to_str() {
            Some("--config") => &mut config_path,
            _ => return Err("Expected --config PATH".into()),
        };
        if slot.is_some() {
            return Err("Repeated configuration argument".into());
        }
        *slot = Some(PathBuf::from(
            args.next().ok_or("Missing configuration path")?,
        ));
    }
    let bytes = read_private(
        &config_path.ok_or("--config is required")?,
        65536,
        Some(effective_uid()),
    )?;
    let doc =
        forge_ci_common::strict_json::strict_parse(&bytes).map_err(|_| "Invalid delivery JSON")?;
    let cfg = DeliveryConfig::parse(&doc).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))
        .map_err(|_| "Cannot install stop handler")?;
    let mut worker =
        forge_postgres::publication_composition::external_delivery_worker(cfg, stop.clone())?;
    while !stop.load(Ordering::SeqCst) {
        match worker.run_once() {
            Ok(true) => continue,
            Ok(false) => (),
            Err(_) => eprintln!("External delivery action unavailable"),
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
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
