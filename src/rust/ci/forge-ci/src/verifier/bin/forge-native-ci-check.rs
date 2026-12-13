fn main() {
    match forge_ci::verifier::public_main() {
        Ok(code) => std::process::exit(code),
        Err(_) => {
            eprintln!("Trusted native CI supervision failed.");
            let exit = if std::env::args_os()
                .nth(1)
                .is_some_and(|arg| arg == "--order2")
            {
                forge_ci::verifier::order2::ERROR_EXIT
            } else {
                1
            };
            std::process::exit(exit)
        }
    }
}
