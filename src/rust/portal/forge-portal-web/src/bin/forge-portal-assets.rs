//! Write a deterministic portal asset bundle.
mod asset_cli;

fn main() {
    if let Err(error) = asset_cli::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
