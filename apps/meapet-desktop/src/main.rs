//! MeaPet Phase 1 MVP desktop host executable (`meapet-desktop`).

use std::process::ExitCode;

use meapet_desktop::{parse_cli_args, print_usage, run_desktop};

fn main() -> ExitCode {
    match parse_cli_args(std::env::args().skip(1)) {
        Ok(None) => {
            print_usage();
            ExitCode::SUCCESS
        }
        Ok(Some(cfg)) => match run_desktop(cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("[meapet-desktop] error: {err}");
                ExitCode::FAILURE
            }
        },
        Err(msg) => {
            eprintln!("[meapet-desktop] {msg}");
            print_usage();
            ExitCode::from(2)
        }
    }
}
