//! CLI binary for Phase 0 Gate 1 & Gate 2: native transparent pet window PoC
//! (PNG/WebP sprite renderer + optional Live2D Cubism Native renderer).

use std::path::PathBuf;
use std::process::ExitCode;

use meapet_pet_window::hit_mask::DEFAULT_ALPHA_THRESHOLD;
use meapet_pet_window::{run_pet_window, PetWindowConfig};

fn print_usage() {
    eprintln!(
        "meapet-pet-window — Phase 0 Gate 1 & Gate 2 transparent desktop pet window PoC\n\
         \n\
         USAGE:\n\
           meapet-pet-window --sprite <PATH> [OPTIONS]\n\
           meapet-pet-window --live2d <MODEL3.JSON> [--sprite <FALLBACK_PATH>] [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --sprite <PATH>            External alpha PNG/WebP sprite (or env MEAPET_SPRITE; also fallback for --live2d)\n\
           --live2d <MODEL3.JSON>     External Live2D .model3.json (or env MEAPET_LIVE2D_MODEL; requires --features live2d)\n\
           --fps <1-120>              Live2D target animation FPS (default: 60)\n\
           --motion <GROUP[:INDEX]>   Initial Live2D motion (e.g. Idle:0, Angry:0)\n\
           --expression <NAME>        Initial Live2D expression ID\n\
           --scale <FLOAT>            Scale factor (default: 1.0)\n\
           --width <PX>               Explicit target width (preserves aspect ratio if --height omitted)\n\
           --height <PX>              Explicit target height (preserves aspect ratio if --width omitted)\n\
           --alpha-threshold <0-255>  Pixel alpha hit-test threshold (default: {DEFAULT_ALPHA_THRESHOLD})\n\
           --x <INT>                  Initial screen X coordinate\n\
           --y <INT>                  Initial screen Y coordinate\n\
           --drag-threshold <FLOAT>   Drag activation distance in px (default: 5.0)\n\
           --show-taskbar             Keep window in taskbar (default: hidden)\n\
           --clip-visual-alpha        Zero visual alpha for pixels <= threshold on Win32\n\
           --metrics-after-ms <MS>    Sample CPU, RSS MB, HWND styles, Live2D stats & WM_NCHITTEST after N ms\n\
           --exit-after-metrics       Exit cleanly immediately after printing metrics JSON\n\
           --smoke-test               Shortcut for --metrics-after-ms 3500 --exit-after-metrics\n\
           --right-click-quits        Exit cleanly on opaque right-click\n\
           --ipc-endpoint <NAME>      Local IPC endpoint name (or env MEAPET_IPC_ENDPOINT; default: meapet-<pid>)\n\
           --no-ipc                   Disable starting the local IPC server\n\
           --panel-bin <PATH>         Path to meapet-panel binary launched on double-click (or env MEAPET_PANEL_BIN)\n\
           -h, --help                 Show this help message"
    );
}

fn parse_args() -> Result<Option<PetWindowConfig>, String> {
    let mut args = std::env::args().skip(1);
    let mut sprite_path: Option<PathBuf> = std::env::var_os("MEAPET_SPRITE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut live2d_model_path: Option<PathBuf> = std::env::var_os("MEAPET_LIVE2D_MODEL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut fps: u32 = 60;
    let mut motion: Option<String> = None;
    let mut expression: Option<String> = None;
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
    let mut ipc_enabled = true;
    let mut ipc_endpoint: Option<String> = std::env::var("MEAPET_IPC_ENDPOINT")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let mut panel_bin: Option<PathBuf> = std::env::var_os("MEAPET_PANEL_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);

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
            "--live2d" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--live2d requires a .model3.json path".to_string())?;
                live2d_model_path = Some(PathBuf::from(val));
            }
            "--fps" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--fps requires an integer (1..=120)".to_string())?;
                fps = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --fps '{val}'"))?;
                if fps == 0 || fps > 120 {
                    return Err("--fps must be between 1 and 120".to_string());
                }
            }
            "--motion" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--motion requires a group name (e.g. Idle:0)".to_string())?;
                motion = Some(val);
            }
            "--expression" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--expression requires an expression name".to_string())?;
                expression = Some(val);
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
            "--ipc-endpoint" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--ipc-endpoint requires an endpoint name".to_string())?;
                ipc_endpoint = Some(val);
            }
            "--no-ipc" => ipc_enabled = false,
            "--panel-bin" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--panel-bin requires a file path".to_string())?;
                panel_bin = Some(PathBuf::from(val));
            }
            other => {
                return Err(format!("unknown argument '{other}' (use --help)"));
            }
        }
    }

    if sprite_path.is_none() && live2d_model_path.is_none() {
        return Err(
            "missing input: pass --sprite <path> or --live2d <model3.json> (or set MEAPET_SPRITE / MEAPET_LIVE2D_MODEL)"
                .to_string(),
        );
    }

    let initial_position = match (pos_x, pos_y) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err("--x and --y must be provided together".to_string()),
    };

    let mut config = if let Some(model) = live2d_model_path {
        PetWindowConfig::new_live2d(model, sprite_path)
    } else {
        PetWindowConfig::new(sprite_path.expect("checked above"))
    };
    config.fps = fps;
    config.motion = motion;
    config.expression = expression;
    config.scale = scale;
    config.width = width;
    config.height = height;
    config.alpha_threshold = alpha_threshold;
    config.initial_position = initial_position;
    config.drag_threshold_px = drag_threshold_px;
    config.skip_taskbar = skip_taskbar;
    config.clip_visual_alpha = clip_visual_alpha;
    config.metrics_after_ms = metrics_after_ms;
    config.exit_after_metrics = exit_after_metrics;
    config.right_click_quits = right_click_quits;
    config.ipc_enabled = ipc_enabled;
    config.ipc_endpoint = ipc_endpoint;
    config.panel_bin = panel_bin;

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
