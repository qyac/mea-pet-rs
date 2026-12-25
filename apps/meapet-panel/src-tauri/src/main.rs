//! CLI & GUI entrypoint for `meapet-panel` (Tauri v2 interactive panel).

use std::process::ExitCode;

use meapet_panel_lib::{parse_cli_args, print_usage, run_gui, run_smoke_test};

fn main() -> ExitCode {
    let env_endpoint = std::env::var("MEAPET_IPC_ENDPOINT").ok();
    let cfg = match parse_cli_args(std::env::args().skip(1), env_endpoint) {
        Ok(None) => {
            print_usage();
            return ExitCode::SUCCESS;
        }
        Ok(Some(c)) => c,
        Err(msg) => {
            eprintln!("[meapet-panel] {msg}");
            print_usage();
            return ExitCode::from(2);
        }
    };

    if cfg.smoke_test {
        match run_smoke_test(&cfg) {
            Ok(report) => {
                match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(e) => {
                        eprintln!("[meapet-panel] JSON serialize error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                return if report.ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
            Err(err) => {
                let err_json = serde_json::json!({
                    "ok": false,
                    "endpoint": cfg.ipc_endpoint,
                    "error": err,
                });
                println!("{err_json}");
                return ExitCode::FAILURE;
            }
        }
    }

    match run_gui(cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[meapet-panel] {err}");
            ExitCode::FAILURE
        }
    }
}
