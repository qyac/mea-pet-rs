//! CLI binary for Phase 0 Gate 1: native transparent pet window & click-through PoC.

use std::path::PathBuf;
use std::process::ExitCode;

use meapet_pet_window::hit_mask::DEFAULT_ALPHA_THRESHOLD;
use meapet_pet_window::{run_pet_window, PetWindowConfig};

fn print_usage() {
    eprintln!(
        "meapet-pet-window — Phase 0 Gate 1 transparent desktop pet window PoC\n\
         \n\
         USAGE:\n\
           meapet-pet-window --sprite <PATH> [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --sprite <PATH>            Path to external alpha PNG or WebP sprite (or env MEAPET_SPRITE)\n\
           --scale <FLOAT>            Scale factor (default: 1.0, e.g. 0.5)\n\
           --width <PX>               Explicit target width (requires --height)\n\
           --height <PX>              Explicit target height (requires --width)\n\
           --alpha-threshold <0-255>  Pixel alpha hit-test threshold (default: {DEFAULT_ALPHA_THRESHOLD})\n\
           --x <INT>                  Initial screen X coordinate\n\
           --y <INT>                  Initial screen Y coordinate\n\
           --drag-threshold <FLOAT>   Drag activation distance in px (default: 5.0)\n\
           --show-taskbar             Keep window in taskbar (default: hidden)\n\
           --clip-visual-alpha        Zero visual alpha for pixels <= threshold on Win32\n\
           --metrics-after-ms <MS>    Sample idle CPU, RSS MB, HWND styles & WM_NCHITTEST after N ms\n\
           --exit-after-metrics       Exit cleanly immediately after printing metrics JSON\n\
           --smoke-test               Shortcut for --metrics-after-ms 3500 --exit-after-metrics\n\
           --right-click-quits        Exit cleanly on opaque right-click\n\
           -h, --help                 Show this help message"
    );
}

fn parse_args() -> Result<Option<PetWindowConfig>, String> {
    let mut args = std::env::args().skip(1);
    let mut sprite_path: Option<PathBuf> = std::env::var_os("MEAPET_SPRITE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut scale: f32 = 1.0;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut alpha_threshold: u8 = DEFAULT_ALPHA_THRESHOLD;
    let mut pos_x: Option<i32> = None;
    let mut pos_y: Option<i32> = None;
    let mut drag_threshold_px: f32 = 5.0;
    let mut skip_taskbar = true;
    let mut clip_visual_alpha = false;
    let mut metrics_after_ms: Option<u64> = None;
    let mut exit_after_metrics = false;
    let mut right_click_quits = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--sprite" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--sprite requires a file path".to_string())?;
                sprite_path = Some(PathBuf::from(val));
            }
            "--scale" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--scale requires a float value".to_string())?;
                scale = val
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --scale '{val}'"))?;
            }
            "--width" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--width requires a positive integer".to_string())?;
                width = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("invalid --width '{val}'"))?,
                );
            }
            "--height" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--height requires a positive integer".to_string())?;
                height = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("invalid --height '{val}'"))?,
                );
            }
            "--alpha-threshold" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--alpha-threshold requires 0..=255".to_string())?;
                alpha_threshold = val
                    .parse::<u8>()
                    .map_err(|_| format!("invalid --alpha-threshold '{val}'"))?;
            }
            "--x" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--x requires an integer".to_string())?;
                pos_x = Some(
                    val.parse::<i32>()
                        .map_err(|_| format!("invalid --x '{val}'"))?,
                );
            }
            "--y" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--y requires an integer".to_string())?;
                pos_y = Some(
                    val.parse::<i32>()
                        .map_err(|_| format!("invalid --y '{val}'"))?,
                );
            }
            "--drag-threshold" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--drag-threshold requires a float".to_string())?;
                drag_threshold_px = val
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --drag-threshold '{val}'"))?;
            }
            "--show-taskbar" => skip_taskbar = false,
            "--clip-visual-alpha" => clip_visual_alpha = true,
            "--metrics-after-ms" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--metrics-after-ms requires milliseconds".to_string())?;
                metrics_after_ms = Some(
                    val.parse::<u64>()
                        .map_err(|_| format!("invalid --metrics-after-ms '{val}'"))?,
                );
            }
            "--exit-after-metrics" => exit_after_metrics = true,
            "--smoke-test" => {
                metrics_after_ms = Some(metrics_after_ms.unwrap_or(3500));
                exit_after_metrics = true;
            }
            "--right-click-quits" => right_click_quits = true,
            other => {
                return Err(format!("unknown argument '{other}' (use --help)"));
            }
        }
    }

    let sprite_path = sprite_path.ok_or_else(|| {
        "missing sprite path: pass --sprite <path> or set MEAPET_SPRITE".to_string()
    })?;

    let target_size = match (width, height) {
        (Some(w), Some(h)) => Some((w, h)),
        (None, None) => None,
        _ => return Err("--width and --height must be provided together".to_string()),
    };

    let initial_position = match (pos_x, pos_y) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err("--x and --y must be provided together".to_string()),
    };

    let mut config = PetWindowConfig::new(sprite_path);
    config.scale = scale;
    config.target_size = target_size;
    config.alpha_threshold = alpha_threshold;
    config.initial_position = initial_position;
    config.drag_threshold_px = drag_threshold_px;
    config.skip_taskbar = skip_taskbar;
    config.clip_visual_alpha = clip_visual_alpha;
    config.metrics_after_ms = metrics_after_ms;
    config.exit_after_metrics = exit_after_metrics;
    config.right_click_quits = right_click_quits;

    Ok(Some(config))
}

fn main() -> ExitCode {
    match parse_args() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(config)) => match run_pet_window(config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("[pet-window] error: {err}");
                ExitCode::FAILURE
            }
        },
        Err(msg) => {
            eprintln!("[pet-window] {msg}");
            print_usage();
            ExitCode::from(2)
        }
    }
}
