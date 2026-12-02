//! Native launcher for weft-t8l-scope. See `--help`.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use cog_t8l_scope::args::{HELP, Parsed, parse};
    use std::process::ExitCode;

    let argv: Vec<String> = std::env::args().skip(1).collect();
    match parse(&argv) {
        Ok(Parsed::Help) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Parsed::Run(args)) => match cog_t8l_scope::run_native(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("weft-t8l-scope: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("weft-t8l-scope: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
