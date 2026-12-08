//! Collect the diagnostic repository-wide metric on an operator's checkout.
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(output), revision) = (args.next(), args.next()) else {
        eprintln!("usage: forge-ci-coverage <new-evidence-directory> [expected-commit]");
        return ExitCode::FAILURE;
    };
    if args.next().is_some() {
        eprintln!("usage: forge-ci-coverage <new-evidence-directory> [expected-commit]");
        return ExitCode::FAILURE;
    }
    match forge_ci::verifier::measure_checkout_coverage(Path::new(&output), revision.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("checkout coverage: {err}");
            ExitCode::FAILURE
        }
    }
}
