//! Release launcher for the guardian's commit/tree subprocess boundary.

use forge_ci::verifier::order2::{launch, ERROR_EXIT};
use forge_clients::process::SystemProcessClient;

fn main() {
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "invalid launcher arguments".to_string())
        })
        .collect::<Result<Vec<_>, _>>();
    let result = args.and_then(|args| {
        launch(
            &args,
            &SystemProcessClient::default(),
            std::io::stdout().lock(),
        )
    });
    match result {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("forge-order2-check: {error}");
            std::process::exit(ERROR_EXIT);
        }
    }
}
