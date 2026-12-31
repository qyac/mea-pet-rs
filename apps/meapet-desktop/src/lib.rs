//! MeaPet Phase 1 MVP desktop host library.
//!
//! Coordinates `meapet-core::AppRuntime`, `meapet-protocol::IpcServer`, `meapet-pet-window`,
//! native system tray (`tray`), and platform-adaptive speech bubble (`bubble`).

pub mod bubble;
pub mod context_menu;
pub mod region_select;
pub mod tray;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meapet_config::{
    clamp_position_to_work_areas, load_pet_window_state, parse_or_migrate_value,
    resolve_default_data_dir, save_pet_window_state, state_path_for_config, CharacterConfig,
    ConfigV2, Live2dConfig, PetWindowState, ScreenRect, PET_WINDOW_STATE_FILENAME,
};
use meapet_core::{run_cli_doctor, AppRuntime, RuntimeEvent, RuntimeOptions};
use meapet_pet_window::interaction::{PetEvent, PointerButton};
use meapet_pet_window::platform::monitor_work_areas;
use meapet_pet_window::{run_pet_window_with_hooks, PetControlHandle, PetWindowConfig, PetWindowHooks};
use meapet_protocol::{default_endpoint_for_pid, IpcServer, PanelCommand, PetSnapshot};
use meapet_vision::{NativeScreenCapturer, VisionService};
#[cfg(target_os = "windows")]
use meapet_vision::{CaptureScope, ConsentOutcome, ConsentPrompter, ConsentRequest};

use crate::bubble::{PetAnchor, SpeechBubbleHost};
use crate::context_menu::{show_pet_context_menu, ContextMenuAction, ContextMenuState};
use crate::tray::{DesktopTray, TrayAction};

/// Built-in zero-dependency transparent fallback mascot PNG (256x256, MIT-licensed).
/// Used only when neither `--sprite`/`--live2d` nor external `sprites/` / `live2d/` assets are found.
const EMBEDDED_DEFAULT_PET_PNG: &[u8] = include_bytes!("../assets/default_pet.png");

const DEFAULT_SPRITE_WIDTH_PX: u32 = 280;
const DEFAULT_EMBEDDED_WIDTH_PX: u32 = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedLaunchAssets {
    live2d_model_path: Option<PathBuf>,
    sprite_path: Option<PathBuf>,
    used_embedded_fallback: bool,
}

/// Read-only peek at `config_path` (without mutating disk or creating backups) so GUI asset
/// discovery can run before `AppRuntime::start` and report the true initial renderer name.
fn peek_config_read_only(config_path: Option<&Path>) -> ConfigV2 {
    let Some(path) = config_path else {
        return ConfigV2::default();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return ConfigV2::default();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return ConfigV2::default();
    };
    parse_or_migrate_value(val)
        .map(|m| m.config)
        .unwrap_or_default()
}

fn push_unique_dir(roots: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dir.as_os_str().is_empty() && !roots.iter().any(|existing| existing == &dir) {
        roots.push(dir);
    }
}

/// Collects candidate asset root directories in priority order:
/// 1. Config / portable data directory
/// 2. Executable directory
/// 3. Current working directory
/// 4. Workspace root when running directly from `target/debug` or `target/release`
fn collect_asset_search_roots(
    config_dir: Option<&Path>,
    exe_path: Option<&Path>,
    cwd: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(d) = config_dir {
        push_unique_dir(&mut roots, d.to_path_buf());
    }
    if let Some(exe_dir) = exe_path.and_then(Path::parent) {
        push_unique_dir(&mut roots, exe_dir.to_path_buf());
        if let Some(target_dir) = exe_dir.parent() {
            if target_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("target"))
                .unwrap_or(false)
            {
                if let Some(workspace_root) = target_dir.parent() {
                    push_unique_dir(&mut roots, workspace_root.to_path_buf());
                }
            }
        }
    }
    if let Some(d) = cwd {
        push_unique_dir(&mut roots, d.to_path_buf());
    }
    roots
}

fn resolve_relative_or_abs(base: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let p = Path::new(trimmed);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn is_supported_sprite_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("webp") || e.eq_ignore_ascii_case("png"))
            .unwrap_or(false)
}

fn discover_sprite_in_dir(dir: &Path, character: &CharacterConfig) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let outfit = character.default_outfit.trim();
    let direction = character.default_direction.trim();

    // 1. Exact upstream MeaPet default sprite (e.g. `mea01A_001.webp` / `.png`)
    if !outfit.is_empty() && !direction.is_empty() {
        for ext in ["webp", "png"] {
            let exact = dir.join(format!("mea{outfit}{direction}_001.{ext}"));
            if exact.is_file() {
                return Some(exact);
            }
        }
    }

    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| is_supported_sprite_file(p))
        .collect();
    files.sort();
    if files.is_empty() {
        return None;
    }

    // 2. Prefix match `mea{outfit}{direction}_`
    if !outfit.is_empty() && !direction.is_empty() {
        let prefix = format!("mea{outfit}{direction}_").to_ascii_lowercase();
        if let Some(found) = files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase().starts_with(&prefix))
                .unwrap_or(false)
        }) {
            return Some(found.clone());
        }
    }

    // 3. Outfit prefix match `mea{outfit}`
    if !outfit.is_empty() {
        let prefix = format!("mea{outfit}").to_ascii_lowercase();
        if let Some(found) = files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase().starts_with(&prefix))
                .unwrap_or(false)
        }) {
            return Some(found.clone());
        }
    }

    // 4. First deterministic PNG/WebP sprite in directory
    files.into_iter().next()
}

fn discover_live2d_in_dir(dir: &Path) -> Option<PathBuf> {
    if dir.is_file() {
        let is_model = dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase().ends_with(".model3.json"))
            .unwrap_or(false);
        return if is_model { Some(dir.to_path_buf()) } else { None };
    }
    if !dir.is_dir() {
        return None;
    }

    let direct_mea = dir.join("mea.model3.json");
    if direct_mea.is_file() {
        return Some(direct_mea);
    }

    let mut direct_models: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase().ends_with(".model3.json"))
                .unwrap_or(false)
        {
            direct_models.push(path);
        } else if path.is_dir() {
            subdirs.push(path);
        }
    }
    direct_models.sort();
    if let Some(found) = direct_models.into_iter().next() {
        return Some(found);
    }

    subdirs.sort();
    for sub in subdirs {
        let sub_mea = sub.join("mea.model3.json");
        if sub_mea.is_file() {
            return Some(sub_mea);
        }
        let mut nested: Vec<PathBuf> = std::fs::read_dir(&sub)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.to_ascii_lowercase().ends_with(".model3.json"))
                        .unwrap_or(false)
            })
            .collect();
        nested.sort();
        if let Some(found) = nested.into_iter().next() {
            return Some(found);
        }
    }
    None
}

fn discover_sprite(character: &CharacterConfig, search_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in search_roots {
        if !character.sprite_dir.trim().is_empty() {
            let configured = resolve_relative_or_abs(root, &character.sprite_dir);
            if let Some(found) = discover_sprite_in_dir(&configured, character) {
                return Some(found);
            }
        }
        let default_dir = root.join("sprites");
        if let Some(found) = discover_sprite_in_dir(&default_dir, character) {
            return Some(found);
        }
    }
    None
}

fn discover_live2d_model(live2d: &Live2dConfig, search_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in search_roots {
        if !live2d.model_dir.trim().is_empty() {
            let configured = resolve_relative_or_abs(root, &live2d.model_dir);
            if let Some(found) = discover_live2d_in_dir(&configured) {
                return Some(found);
            }
        }
        for rel in ["live2d/model/mea_live2d", "live2d/model"] {
            let candidate = root.join(rel);
            if let Some(found) = discover_live2d_in_dir(&candidate) {
                return Some(found);
            }
        }
    }
    None
}

fn resolve_launch_assets(
    cli: &DesktopCliConfig,
    cfg: &ConfigV2,
    search_roots: &[PathBuf],
    live2d_compiled: bool,
) -> ResolvedLaunchAssets {
    // 1. Explicit CLI override always wins
    if cli.live2d_model_path.is_some() || cli.sprite_path.is_some() {
        let fallback_sprite = cli
            .sprite_path
            .clone()
            .or_else(|| discover_sprite(&cfg.character, search_roots));
        return ResolvedLaunchAssets {
            live2d_model_path: cli.live2d_model_path.clone(),
            sprite_path: fallback_sprite,
            used_embedded_fallback: false,
        };
    }

    // 2. Auto-discover external upstream sprites & Live2D models
    let discovered_sprite = discover_sprite(&cfg.character, search_roots);
    let discovered_live2d = if live2d_compiled {
        discover_live2d_model(&cfg.live2d, search_roots)
    } else {
        None
    };

    if let Some(model) = discovered_live2d {
        if cfg.live2d.enabled || discovered_sprite.is_none() {
            return ResolvedLaunchAssets {
                live2d_model_path: Some(model),
                sprite_path: discovered_sprite,
                used_embedded_fallback: false,
            };
        }
    }

    if let Some(sprite) = discovered_sprite {
        return ResolvedLaunchAssets {
            live2d_model_path: None,
            sprite_path: Some(sprite),
            used_embedded_fallback: false,
        };
    }

    // 3. Zero-asset embedded fallback so double-click always opens a working pet window
    ResolvedLaunchAssets {
        live2d_model_path: None,
        sprite_path: None,
        used_embedded_fallback: true,
    }
}

/// Parsed CLI options for `meapet-desktop`.
#[derive(Clone, Debug, Default)]
pub struct DesktopCliConfig {
    pub doctor: bool,
    pub precache_interactions: bool,
    pub doctor_format: String,
    pub headless: bool,
    pub config_path: Option<PathBuf>,
    pub db_path: Option<PathBuf>,
    pub ipc_endpoint: Option<String>,
    pub sprite_path: Option<PathBuf>,
    pub live2d_model_path: Option<PathBuf>,
    pub panel_bin: Option<PathBuf>,
    pub width: Option<u32>,
    pub fps: Option<u32>,
    pub exit_after_ms: Option<u64>,
    pub enable_audio: bool,
}

pub fn print_usage() {
    eprintln!(
        "meapet-desktop — MeaPet Native Desktop Pet Host\n\
         \n\
         USAGE:\n\
           meapet-desktop [OPTIONS]\n\
         \n\
         DEFAULT LAUNCH:\n\
           Running with no flags launches the GUI pet window directly, auto-discovering\n\
           external sprites (`sprites/`) and Live2D models (`live2d/model/`), or falling back\n\
           to the built-in default mascot if no external assets are present.\n\
           When `--config`/`--db` are omitted, data is stored in the portable install folder\n\
           (or `%APPDATA%\\MeaPet` / XDG data dir when running from Cargo `target/`).\n\
         \n\
         OPTIONS:\n\
           --precache-interactions    Generate local Chinese or Japanese interaction WAVs\n\
           --doctor                   Run unified honest diagnostics across config, memory, backend, MCP, TTS, and audio\n\
           --doctor-format <json|text> Output format for --doctor (default: json)\n\
           --headless                 Run AppRuntime + local IPC server without opening GUI windows\n\
           --config <PATH>            Path to config.json (auto-migrates v1 -> v2 with config.v1.bak.json)\n\
           --db <PATH>                Path to mea_memory.db (Schema v7 compatible, auto-backs up before upgrade)\n\
           --ipc-endpoint <NAME>      Local Named Pipe / Unix Socket IPC endpoint name\n\
           --sprite <PATH>            PNG/WebP sprite for native transparent pet window\n\
           --live2d <MODEL3.JSON>     Live2D model (requires --features live2d)\n\
           --panel-bin <PATH>         Explicit path to meapet-panel executable\n\
           --width <PX>               Target pet window width (overrides default scale/long-edge)\n\
           --fps <1-120>              Live2D animation FPS (default: 30)\n\
           --exit-after-ms <MS>       Exit cleanly after N milliseconds (smoke/automation helper)\n\
           --no-audio                 Disable audio output device initialization\n\
           -h, --help                 Show this help message"
    );
}

pub fn parse_cli_args<I, S>(args: I) -> Result<Option<DesktopCliConfig>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut cfg = DesktopCliConfig {
        doctor_format: "json".to_string(),
        enable_audio: true,
        ..DesktopCliConfig::default()
    };
    let mut iter = args.into_iter();
    while let Some(raw) = iter.next() {
        let arg = raw.as_ref();
        match arg {
            "-h" | "--help" => return Ok(None),
            "--doctor" => cfg.doctor = true,
            "--precache-interactions" => cfg.precache_interactions = true,
            "--doctor-format" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--doctor-format requires 'json' or 'text'".to_string())?;
                cfg.doctor_format = v.as_ref().to_ascii_lowercase();
            }
            "--headless" => {
                cfg.headless = true;
                cfg.enable_audio = false;
            }
            "--no-audio" => cfg.enable_audio = false,
            "--config" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--config requires a path".to_string())?;
                cfg.config_path = Some(PathBuf::from(v.as_ref()));
            }
            "--db" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--db requires a path".to_string())?;
                cfg.db_path = Some(PathBuf::from(v.as_ref()));
            }
            "--ipc-endpoint" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--ipc-endpoint requires a name".to_string())?;
                cfg.ipc_endpoint = Some(v.as_ref().to_string());
            }
            "--sprite" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--sprite requires a path".to_string())?;
                cfg.sprite_path = Some(PathBuf::from(v.as_ref()));
            }
            "--live2d" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--live2d requires a .model3.json path".to_string())?;
                cfg.live2d_model_path = Some(PathBuf::from(v.as_ref()));
            }
            "--panel-bin" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--panel-bin requires a path".to_string())?;
                cfg.panel_bin = Some(PathBuf::from(v.as_ref()));
            }
            "--width" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--width requires an integer".to_string())?;
                cfg.width = Some(
                    v.as_ref()
                        .parse::<u32>()
                        .map_err(|_| format!("invalid --width '{}'", v.as_ref()))?,
                );
            }
            "--fps" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--fps requires an integer".to_string())?;
                cfg.fps = Some(
                    v.as_ref()
                        .parse::<u32>()
                        .map_err(|_| format!("invalid --fps '{}'", v.as_ref()))?,
                );
            }
            "--exit-after-ms" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--exit-after-ms requires milliseconds".to_string())?;
                cfg.exit_after_ms = Some(
                    v.as_ref()
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --exit-after-ms '{}'", v.as_ref()))?,
                );
            }
            other => return Err(format!("unknown argument '{other}' (use --help)")),
        }
    }
    Ok(Some(cfg))
}

/// Runs `meapet-desktop` according to parsed CLI options.
pub fn run_desktop(cli: DesktopCliConfig) -> Result<(), String> {
    let tokio_rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .thread_name("meapet-core")
        .build()
        .map_err(|e| format!("failed to build tokio runtime: {e}"))?;

    let mut cli = cli;
    let default_data_dir = resolve_default_data_dir();
    if cli.config_path.is_none() {
        cli.config_path = Some(default_data_dir.join("config.json"));
    }
    if cli.db_path.is_none() {
        cli.db_path = Some(default_data_dir.join("mea_memory.db"));
    }

    if cli.precache_interactions {
        let path = cli.config_path.as_deref().ok_or("缺少配置路径")?;
        let raw = std::fs::read_to_string(path).map_err(|e|e.to_string())?;
        let json = serde_json::from_str(&raw).map_err(|e|e.to_string())?;
        let cfg = parse_or_migrate_value(json).map_err(|e|e.to_string())?.config;
        let base = path.parent().unwrap_or(Path::new("."));
        let count = tokio_rt.block_on(meapet_core::interaction::precache(cfg, base))?;
        println!("Generated {count} new interaction clips");
        return Ok(());
    }
    if cli.doctor {
        let report = tokio_rt.block_on(run_cli_doctor(
            cli.config_path.as_deref(),
            cli.db_path.as_deref(),
        ))?;
        if cli.doctor_format == "text" {
            println!(
                "MeaPet Doctor: overall_ready={} mode={} memory_v{} memories={}",
                report.overall_ready,
                report.config.mode,
                report.memory.schema_version,
                report.memory.memory_count
            );
        } else {
            let json = serde_json::to_string_pretty(&report)
                .map_err(|e| format!("serialize doctor JSON failed: {e}"))?;
            println!("{json}");
        }
        return Ok(());
    }

    let is_gui = !cli.headless;
    let pre_assets = if is_gui {
        let preview_cfg = peek_config_read_only(cli.config_path.as_deref());
        let config_dir = cli
            .config_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .or(Some(default_data_dir.as_path()));
        let current_exe = std::env::current_exe().ok();
        let cwd = std::env::current_dir().ok();
        let search_roots =
            collect_asset_search_roots(config_dir, current_exe.as_deref(), cwd.as_deref());
        Some(resolve_launch_assets(
            &cli,
            &preview_cfg,
            &search_roots,
            cfg!(feature = "live2d"),
        ))
    } else {
        None
    };

    let vision_service = if is_gui {
        build_gui_vision_service()
    } else {
        Arc::new(VisionService::headless_default())
    };

    let initial_renderer = if pre_assets
        .as_ref()
        .is_some_and(|a| a.live2d_model_path.is_some())
        || cli.live2d_model_path.is_some()
    {
        "live2d"
    } else {
        "png"
    };

    let rt_opts = RuntimeOptions {
        config_path: cli.config_path.clone(),
        memory_db_path: cli.db_path.clone(),
        renderer_name: initial_renderer.to_string(),
        enable_audio_output: cli.enable_audio,
        vision_service: Some(vision_service),
        ..RuntimeOptions::headless_in_memory()
    };

    let app_runtime = tokio_rt.block_on(AppRuntime::start(rt_opts))?;
    let endpoint = cli
        .ipc_endpoint
        .clone()
        .unwrap_or_else(|| default_endpoint_for_pid(std::process::id()));

    if !is_gui {
        run_headless_host(app_runtime, &tokio_rt, &endpoint, cli.exit_after_ms)?;
        return Ok(());
    }

    run_gui_host(
        app_runtime,
        &tokio_rt,
        cli,
        &endpoint,
        Some(default_data_dir.as_path()),
    )
}

/// Builds a GUI [`VisionService`] backed by a native per-shot privacy confirmation dialog
/// on Windows (defaulting to Deny / No button; never caches session approval).
fn build_gui_vision_service() -> Arc<VisionService> {
    #[cfg(target_os = "windows")]
    {
        struct Win32ConsentPrompter;
        impl ConsentPrompter for Win32ConsentPrompter {
            fn prompt(&self, request: &ConsentRequest) -> ConsentOutcome {
                use std::ffi::OsStr;
                use std::os::windows::ffi::OsStrExt;
                use std::ptr;
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_TOPMOST, MB_YESNO,
                };

                let scope_desc = request.requested_scope.describe_for_user();
                let cloud_note = if request.cloud_target {
                    "\n注意：本次识图将发送至已配置的云端模型（不会写入本地磁盘）。"
                } else {
                    "\n本次识图仅在本机内存中处理，不会写入磁盘。"
                };
                let body = format!(
                    "MeaPet 请求执行一次屏幕截图：\n范围：{scope_desc}{cloud_note}\n\n仅对本次请求有效（不会记住授权）。是否允许？"
                );
                let title = "MeaPet 隐私确认 · 单次屏幕截图";
                let w_body: Vec<u16> = OsStr::new(&body).encode_wide().chain(Some(0)).collect();
                let w_title: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
                let res = unsafe {
                    MessageBoxW(
                        ptr::null_mut(),
                        w_body.as_ptr(),
                        w_title.as_ptr(),
                        MB_YESNO | MB_ICONQUESTION | MB_TOPMOST | MB_DEFBUTTON2,
                    )
                };
                if res == IDYES {
                    if matches!(request.requested_scope, CaptureScope::Region { .. }) {
                        if let Some(region) = crate::region_select::select_screen_region_interactive() {
                            ConsentOutcome::Approved(CaptureScope::Region { region })
                        } else {
                            ConsentOutcome::Denied
                        }
                    } else {
                        ConsentOutcome::Approved(request.requested_scope.clone())
                    }
                } else {
                    ConsentOutcome::Denied
                }
            }
        }
        Arc::new(VisionService::new(
            Arc::new(Win32ConsentPrompter),
            Arc::new(NativeScreenCapturer),
            Duration::from_secs(30),
            true,
        ))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(VisionService::new(
            Arc::new(meapet_vision::AlwaysDenyPrompter),
            Arc::new(NativeScreenCapturer),
            Duration::from_secs(30),
            false,
        ))
    }
}

fn run_headless_host(
    runtime: Arc<AppRuntime>,
    tokio_rt: &tokio::runtime::Runtime,
    endpoint: &str,
    exit_after_ms: Option<u64>,
) -> Result<(), String> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let chat_count = Arc::new(AtomicU64::new(0));
    let last_chat = Arc::new(Mutex::new(None::<String>));
    let last_motion = Arc::new(Mutex::new(None::<String>));
    let last_expr = Arc::new(Mutex::new(None::<String>));
    let standby = Arc::new(AtomicBool::new(false));

    let handle = tokio_rt.handle().clone();
    let rt_for_ipc = Arc::clone(&runtime);
    let stop_for_ipc = Arc::clone(&stop_flag);
    let count_for_ipc = Arc::clone(&chat_count);
    let chat_for_ipc = Arc::clone(&last_chat);
    let motion_for_ipc = Arc::clone(&last_motion);
    let expr_for_ipc = Arc::clone(&last_expr);
    let standby_for_ipc = Arc::clone(&standby);

    let server = Arc::new(
        IpcServer::bind(endpoint, move |req| {
            let make_snap = || PetSnapshot {
                render_mode: "headless".to_string(),
                window_pos: [0, 0],
                window_size: [0, 0],
                standby_click_through: standby_for_ipc.load(Ordering::Acquire),
                last_motion: motion_for_ipc.lock().unwrap().clone(),
                last_expression: expr_for_ipc.lock().unwrap().clone(),
                last_chat_text: chat_for_ipc.lock().unwrap().clone(),
                chat_count: count_for_ipc.load(Ordering::Acquire),
                voice_state: rt_for_ipc.voice_state_snapshot(),
                watcher_enabled: rt_for_ipc.config_snapshot().watcher.enabled,
                ..PetSnapshot::default()
            };
            match &req.command {
                PanelCommand::SubmitChat {
                    text,
                    motion_group,
                    motion_index,
                    ..
                } => {
                    *chat_for_ipc.lock().unwrap() = Some(text.clone());
                    count_for_ipc.fetch_add(1, Ordering::Relaxed);
                    if let Some(g) = motion_group {
                        *motion_for_ipc.lock().unwrap() =
                            Some(format!("{g}:{}", motion_index.unwrap_or(0)));
                    }
                }
                PanelCommand::TriggerMotion { group, index } => {
                    *motion_for_ipc.lock().unwrap() = Some(format!("{group}:{index}"));
                }
                PanelCommand::SetExpression { name } => {
                    *expr_for_ipc.lock().unwrap() = Some(name.clone());
                }
                PanelCommand::SetStandbyClickThrough { enabled } => {
                    standby_for_ipc.store(*enabled, Ordering::Release);
                }
                PanelCommand::Shutdown => {
                    stop_for_ipc.store(true, Ordering::Release);
                }
                _ => {}
            }
            rt_for_ipc.handle_ipc_request(req, &handle, make_snap)
        })
        .map_err(|e| format!("failed to bind IPC server '{endpoint}': {e}"))?,
    );

    eprintln!(
        "[meapet-desktop] headless_ready endpoint={} address={}",
        server.endpoint(),
        server.address()
    );

    // Bridge AppRuntime broadcast events -> connected meapet-panel clients over IPC
    let mut rx = runtime.subscribe();
    let srv_for_events = Arc::clone(&server);
    tokio_rt.spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let kind = ev.event_kind().to_string();
                    if let Ok(payload) = serde_json::to_value(&ev) {
                        srv_for_events.broadcast_runtime_event(kind, payload);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let start = std::time::Instant::now();
    while !stop_flag.load(Ordering::Acquire) {
        if let Some(limit_ms) = exit_after_ms {
            if start.elapsed() >= Duration::from_millis(limit_ms) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    server.shutdown();
    tokio_rt.block_on(runtime.shutdown());
    Ok(())
}

fn run_gui_host(
    runtime: Arc<AppRuntime>,
    tokio_rt: &tokio::runtime::Runtime,
    cli: DesktopCliConfig,
    endpoint: &str,
    portable_data_dir: Option<&Path>,
) -> Result<(), String> {
    let bubble = Arc::new(SpeechBubbleHost::new(true));
    let control_slot: Arc<Mutex<Option<PetControlHandle>>> = Arc::new(Mutex::new(None));
    let ipc_slot: Arc<Mutex<Option<Arc<IpcServer>>>> = Arc::new(Mutex::new(None));
    let window_state_path =
        state_path_for_config(cli.config_path.as_deref(), PET_WINDOW_STATE_FILENAME);
    let saved_win_state = load_pet_window_state(&window_state_path);
    let initial_cfg = runtime.config_snapshot();
    let initial_size_factor = saved_win_state
        .as_ref()
        .map(|s| s.size_factor)
        .unwrap_or(initial_cfg.display.size_factor)
        .clamp(0.3, 3.0);
    let initial_standby = saved_win_state
        .as_ref()
        .map(|s| s.standby_click_through)
        .unwrap_or(false);
    runtime.set_standby(initial_standby);

    // Start system tray wired to pet window & AppRuntime
    let ctrl_for_tray = Arc::clone(&control_slot);
    let rt_for_tray = Arc::clone(&runtime);
    let bubble_for_tray = Arc::clone(&bubble);
    let handle_for_tray = tokio_rt.handle().clone();
    let tray = Arc::new(DesktopTray::start("MeaPet · 桌宠运行中", move |action| match action {
        TrayAction::ShowPanel => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap_or_else(|e| e.into_inner()) {
                ctrl.summon_panel("tray_menu");
            }
        }
        TrayAction::ToggleStandbyClickThrough => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap_or_else(|e| e.into_inner()) {
                ctrl.toggle_standby_click_through();
            }
        }
        TrayAction::ToggleVoiceInput => {
            let rt = Arc::clone(&rt_for_tray);
            let h = handle_for_tray.clone();
            let b = Arc::clone(&bubble_for_tray);
            handle_for_tray.spawn(async move {
                if let Err(err) = rt.toggle_voice_input("toggle", &h) {
                    b.show(err, "neutral", Some(4000));
                }
            });
        }
        TrayAction::WatchScreenNow => {
            let rt = Arc::clone(&rt_for_tray);
            let b = Arc::clone(&bubble_for_tray);
            handle_for_tray.spawn(async move {
                if let Err(err) = rt.trigger_watch_now(None, None).await {
                    b.show(err, "neutral", Some(4000));
                }
            });
        }
        TrayAction::CheckUpdates => {
            let rt = Arc::clone(&rt_for_tray);
            let b = Arc::clone(&bubble_for_tray);
            handle_for_tray.spawn(async move {
                let res = rt.check_updates().await;
                let msg = match res.status.as_str() {
                    "update_available" => format!("发现新版本 {}（当前 {}），请前往 GitHub Release 下载。", res.latest_version, res.current_version),
                    "up_to_date" => format!("当前已是最新版本 {}。", res.current_version),
                    _ => format!("检查更新失败：{}", res.error),
                };
                b.show(msg, "neutral", Some(6000));
            });
        }
        TrayAction::CancelTurn => {
            let rt = Arc::clone(&rt_for_tray);
            handle_for_tray.spawn(async move { rt.cancel_current_turn().await });
        }
        TrayAction::Quit => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap_or_else(|e| e.into_inner()) {
                ctrl.shutdown();
            }
        }
    }));

    let config_dir = cli
        .config_path
        .as_deref()
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .or(portable_data_dir);
    let current_exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    let search_roots = collect_asset_search_roots(config_dir, current_exe.as_deref(), cwd.as_deref());
    let render_roots = search_roots.clone();
    let allow_switch = cli.sprite_path.is_none() && cli.live2d_model_path.is_none();
    let runtime_for_reload = Arc::downgrade(&runtime);
    // Bridge AppRuntime events -> native transparent speech bubble + pet window + tray tooltip + IPC panel
    let mut rx = runtime.subscribe();
    let bubble_for_ev = Arc::clone(&bubble);
    let ctrl_for_ev = Arc::clone(&control_slot);
    let ipc_for_ev = Arc::clone(&ipc_slot);
    let tray_for_ev = Arc::clone(&tray);
    tokio_rt.spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            match &ev {
                RuntimeEvent::TurnStarted { .. } => {
                    tray_for_ev.set_tooltip("MeaPet · 思考回复中…");
                }
                RuntimeEvent::TurnFinished { .. } | RuntimeEvent::TurnFailed { .. } => {
                    tray_for_ev.set_tooltip("MeaPet · 桌宠运行中");
                }
                RuntimeEvent::BubbleUpdate { text, .. } => {
                    bubble_for_ev.show(text.clone(), "neutral", None);
                }
                RuntimeEvent::BubbleFinalize {
                    segment,
                    duration_ms,
                    ..
                } => {
                    bubble_for_ev.show(
                        segment.display_text.clone(),
                        segment.mood.clone(),
                        Some(*duration_ms),
                    );
                }
                RuntimeEvent::VoiceStateChanged { state, detail, .. } => {
                    let tip = match state.as_str() {
                        "listening" => "MeaPet · 正在收音…",
                        "processing" => "MeaPet · 语音转写中…",
                        _ => "MeaPet · 桌宠运行中",
                    };
                    tray_for_ev.set_tooltip(tip);
                    if state == "listening" || state == "error" {
                        bubble_for_ev.show(detail.clone(), "neutral", Some(3000));
                    }
                }
                RuntimeEvent::ConfigReloaded { .. } => {
                    let Some(runtime) = runtime_for_reload.upgrade() else { break };
                    let cfg = runtime.config_snapshot();
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap_or_else(|e| e.into_inner()) {
                        if allow_switch && cfg!(feature = "live2d") {
                            if cfg.live2d.enabled {
                                if let Some(model) = discover_live2d_model(&cfg.live2d, &render_roots) {
                                    ctrl.switch_renderer(Some(model));
                                } else {
                                    bubble_for_ev.show("未找到 Live2D 模型，保留当前形象。", "neutral", Some(3500));
                                }
                            } else {
                                ctrl.switch_renderer(None);
                            }
                        }
                        ctrl.apply_display_tuning(
                            Some(cfg.display.size_factor),
                            Some(cfg.live2d.scale),
                            Some(cfg.live2d.offset_x),
                            Some(cfg.live2d.offset_y),
                            Some(cfg.display.fps),
                        );
                    }
                }
                RuntimeEvent::DisplayUpdated {
                    size_factor,
                    live2d_scale,
                    live2d_offset,
                    fps,
                } => {
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap_or_else(|e| e.into_inner()) {
                        ctrl.apply_display_tuning(
                            Some(*size_factor),
                            Some(*live2d_scale),
                            Some(live2d_offset[0]),
                            Some(live2d_offset[1]),
                            Some(*fps),
                        );
                    }
                }
                RuntimeEvent::MoodChanged { mood } => {
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap_or_else(|e| e.into_inner()) {
                        ctrl.set_expression(mood.clone());
                    }
                }
                RuntimeEvent::MotionRequested { group, index } => {
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap_or_else(|e| e.into_inner()) {
                        ctrl.trigger_motion(group.clone(), Some(*index));
                    }
                }
                RuntimeEvent::TurnCancelled { .. } => {
                    bubble_for_ev.hide();
                    tray_for_ev.set_tooltip("MeaPet · 桌宠运行中");
                }
                _ => {}
            }
            if let Some(ref server) = *ipc_for_ev.lock().unwrap_or_else(|e| e.into_inner()) {
                if let Ok(payload) = serde_json::to_value(&ev) {
                    server.broadcast_runtime_event(ev.event_kind(), payload);
                }
            }
        }
    });

    let assets = resolve_launch_assets(&cli, &initial_cfg, &search_roots, cfg!(feature = "live2d"));

    let render_mode = if assets.live2d_model_path.is_some() {
        "live2d"
    } else {
        "sprite"
    };
    runtime.set_renderer_name(if assets.live2d_model_path.is_some() {
        "live2d"
    } else {
        "png"
    });
    let gui_snap = Arc::new(Mutex::new(PetSnapshot {
        render_mode: render_mode.to_string(),
        standby_click_through: initial_standby,
        size_factor: initial_size_factor,
        live2d_scale: initial_cfg.live2d.scale,
        live2d_offset: [initial_cfg.live2d.offset_x, initial_cfg.live2d.offset_y],
        fps: cli.fps.unwrap_or(initial_cfg.display.fps),
        voice_state: "idle".to_string(),
        watcher_enabled: initial_cfg.watcher.enabled,
        ..PetSnapshot::default()
    }));

    // Start the timer after the renderer is ready. Cold Cubism initialization
    // can take longer than a short smoke-test lifetime.
    let exit_after_ms = cli.exit_after_ms;
    let timer_runtime = tokio_rt.handle().clone();

    let display_scale = if initial_cfg.display.scale.is_finite() && initial_cfg.display.scale > 0.0
    {
        initial_cfg.display.scale
    } else {
        0.5
    };
    let mut pet_cfg = if let Some(model) = assets.live2d_model_path.clone() {
        let mut cfg = PetWindowConfig::new_live2d(model, assets.sprite_path.clone());
        if cfg.sprite_path.is_none() {
            cfg.sprite_bytes = Some(EMBEDDED_DEFAULT_PET_PNG.to_vec());
        }
        cfg.scale = display_scale;
        cfg.width = cli.width;
        cfg
    } else if let Some(sprite) = assets.sprite_path.clone() {
        let mut cfg = PetWindowConfig::new(sprite);
        cfg.scale = display_scale;
        cfg.width = cli.width;
        cfg
    } else {
        let mut cfg = PetWindowConfig::new_embedded_sprite(EMBEDDED_DEFAULT_PET_PNG.to_vec());
        cfg.scale = 1.0;
        cfg.width = cli.width.or(Some(DEFAULT_EMBEDDED_WIDTH_PX));
        cfg
    };
    pet_cfg.fps = cli.fps.unwrap_or(initial_cfg.display.fps);
    pet_cfg.size_factor = initial_size_factor;
    pet_cfg.live2d_viewport_scale = initial_cfg.live2d.scale.clamp(0.3, 3.0);
    pet_cfg.live2d_offset = [initial_cfg.live2d.offset_x, initial_cfg.live2d.offset_y];
    pet_cfg.initial_standby_click_through = initial_standby;
    if let Some(ref st) = saved_win_state {
        let areas: Vec<ScreenRect> = monitor_work_areas()
            .into_iter()
            .map(|(x, y, width, height)| ScreenRect {
                x,
                y,
                width,
                height,
            })
            .collect();
        let base_est_w = pet_cfg.width.unwrap_or(if assets.live2d_model_path.is_some() {
            (600.0 * display_scale * (5.0 / 7.0)).round() as u32
        } else {
            DEFAULT_SPRITE_WIDTH_PX
        });
        let est_w = ((base_est_w as f32) * initial_size_factor)
            .round()
            .clamp(48.0, 2400.0) as u32;
        let est_h = ((est_w as f32) * 1.4).round() as u32;
        let clamped = clamp_position_to_work_areas(st.x, st.y, est_w, est_h, &areas);
        pet_cfg.initial_position = Some(clamped);
    }
    pet_cfg.ipc_enabled = true;
    pet_cfg.ipc_endpoint = Some(endpoint.to_string());
    pet_cfg.panel_bin = cli.panel_bin;

    let rt_handle = tokio_rt.handle().clone();
    let rt_for_ipc = Arc::clone(&runtime);
    let rt_for_pet_ev = Arc::clone(&runtime);
    let rt_for_standby = Arc::clone(&runtime);
    let rt_for_source = Arc::clone(&runtime);
    let ipc_ready_slot = Arc::clone(&ipc_slot);
    let ctrl_ready_slot = Arc::clone(&control_slot);
    let ctrl_for_pet_ev = Arc::clone(&control_slot);
    let bubble_for_geom = Arc::clone(&bubble);
    let bubble_for_menu = Arc::clone(&bubble);
    let tray_for_standby = Arc::clone(&tray);
    let snap_for_geom = Arc::clone(&gui_snap);
    let snap_for_ipc = Arc::clone(&gui_snap);
    let snap_for_pet_ev = Arc::clone(&gui_snap);
    let snap_for_standby = Arc::clone(&gui_snap);
    let snap_for_source = Arc::clone(&gui_snap);
    let state_path_for_ev = window_state_path.clone();
    let state_path_for_standby = window_state_path.clone();
    let handle_for_pet_ev = tokio_rt.handle().clone();
    let welcome_bubble_pending = Arc::new(AtomicBool::new(assets.used_embedded_fallback));
    let welcome_bubble_for_source = Arc::clone(&welcome_bubble_pending);
    let fallback_notice: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let fallback_notice_for_source = Arc::clone(&fallback_notice);

    let hooks = PetWindowHooks {
        on_ipc_ready: Some(Arc::new(move |server| {
            *ipc_ready_slot.lock().unwrap() = Some(server);
        })),
        on_control_ready: Some(Arc::new(move |ctrl| {
            if let Some(limit_ms) = exit_after_ms {
                let timer_ctrl = ctrl.clone();
                timer_runtime.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(limit_ms)).await;
                    timer_ctrl.shutdown();
                });
            }
            *ctrl_ready_slot.lock().unwrap() = Some(ctrl);
        })),
        on_render_source_ready: Some(Arc::new(move |actual_mode, used_embedded, fallback_reason| {
            {
                let mut s = snap_for_source.lock().unwrap_or_else(|e| e.into_inner());
                s.render_mode = actual_mode.to_string();
            }
            rt_for_source.set_renderer_name(if actual_mode == "live2d" {
                "live2d"
            } else {
                "png"
            });
            if used_embedded || fallback_reason.is_some() {
                if let Some(reason) = fallback_reason {
                    *fallback_notice_for_source
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(format!(
                        "Live2D 加载失败，已自动回退到静态形象（{reason}）。双击可打开控制面板检查模型配置。"
                    ));
                }
                welcome_bubble_for_source.store(true, Ordering::Release);
            }
        })),
        on_geometry_changed: Some(Arc::new(move |x, y, width, height| {
            {
                let mut s = snap_for_geom.lock().unwrap();
                s.window_pos = [x, y];
                s.window_size = [width, height];
            }
            bubble_for_geom.set_anchor(PetAnchor {
                x,
                y,
                width,
                height,
            });
            if welcome_bubble_pending.swap(false, Ordering::AcqRel) {
                let msg = fallback_notice
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .unwrap_or_else(|| {
                        "已使用内置默认形象启动～双击可打开控制面板，将立绘放入 sprites/ 或模型放入 live2d/model/ 即可自动加载。".to_string()
                    });
                bubble_for_geom.show(msg, "happy", Some(6000));
            }
        })),
        on_standby_changed: Some(Arc::new(move |enabled| {
            rt_for_standby.set_standby(enabled);
            tray_for_standby.set_tooltip(if enabled {
                "MeaPet · 待机穿透中（点击可恢复）"
            } else {
                "MeaPet · 桌宠运行中"
            });
            let (pos, sf) = {
                let mut s = snap_for_standby.lock().unwrap_or_else(|e| e.into_inner());
                s.standby_click_through = enabled;
                (s.window_pos, s.size_factor)
            };
            let _ = save_pet_window_state(
                &state_path_for_standby,
                &PetWindowState {
                    x: pos[0],
                    y: pos[1],
                    size_factor: sf,
                    standby_click_through: enabled,
                },
            );
        })),
        on_pet_event: Some(Arc::new(move |ev| match ev {
            PetEvent::Click {
                button: PointerButton::Left,
                zone,
                ..
            } => {
                rt_for_pet_ev.schedule_pet_interaction(zone.as_str(), &handle_for_pet_ev);
            }
            PetEvent::DragEnd {
                final_window_origin,
            } => {
                let (sf, standby) = {
                    let s = snap_for_pet_ev.lock().unwrap_or_else(|e| e.into_inner());
                    (s.size_factor, s.standby_click_through)
                };
                let _ = save_pet_window_state(
                    &state_path_for_ev,
                    &PetWindowState {
                        x: final_window_origin.x,
                        y: final_window_origin.y,
                        size_factor: sf,
                        standby_click_through: standby,
                    },
                );
            }
            PetEvent::RightClick { screen, .. } => {
                let snap = snap_for_pet_ev
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let menu_state = ContextMenuState {
                    standby_click_through: snap.standby_click_through,
                    voice_listening: rt_for_pet_ev.voice_state_snapshot() == "listening",
                    watcher_enabled: rt_for_pet_ev.config_snapshot().watcher.enabled,
                    size_factor: snap.size_factor,
                };
                let ctrl_slot = Arc::clone(&ctrl_for_pet_ev);
                let rt = Arc::clone(&rt_for_pet_ev);
                let h = handle_for_pet_ev.clone();
                let b = Arc::clone(&bubble_for_menu);
                let snap_slot = Arc::clone(&snap_for_pet_ev);
                let sp = state_path_for_ev.clone();
                show_pet_context_menu(screen.x, screen.y, menu_state, move |action| match action {
                    ContextMenuAction::OpenPanel => {
                        if let Some(ref c) = *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) {
                            c.summon_panel("context_menu");
                        }
                    }
                    ContextMenuAction::PatHead => {
                        rt.schedule_pet_interaction("upper", &h);
                    }
                    ContextMenuAction::ToggleVoiceInput => {
                        if let Err(err) = rt.toggle_voice_input("toggle", &h) {
                            b.show(err, "neutral", Some(4000));
                        }
                    }
                    ContextMenuAction::WatchScreenNow => {
                        let rt_c = Arc::clone(&rt);
                        let b_c = Arc::clone(&b);
                        h.spawn(async move {
                            if let Err(err) = rt_c.trigger_watch_now(None, None).await {
                                b_c.show(err, "neutral", Some(4000));
                            }
                        });
                    }
                    ContextMenuAction::SetSizeFactor(sf) => {
                        if let Some(ref c) = *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) {
                            c.apply_display_tuning(Some(sf), None, None, None, None);
                        }
                        let (pos, standby) = {
                            let mut s = snap_slot.lock().unwrap_or_else(|e| e.into_inner());
                            s.size_factor = sf;
                            (s.window_pos, s.standby_click_through)
                        };
                        let _ = save_pet_window_state(
                            &sp,
                            &PetWindowState {
                                x: pos[0],
                                y: pos[1],
                                size_factor: sf,
                                standby_click_through: standby,
                            },
                        );
                    }
                    ContextMenuAction::ToggleStandby => {
                        if let Some(ref c) = *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) {
                            c.toggle_standby_click_through();
                        }
                    }
                    ContextMenuAction::CheckUpdates => {
                        let rt_c = Arc::clone(&rt);
                        let b_c = Arc::clone(&b);
                        h.spawn(async move {
                            let res = rt_c.check_updates().await;
                            let msg = match res.status.as_str() {
                                "update_available" => format!("发现新版本 {}（当前 {}）。", res.latest_version, res.current_version),
                                "up_to_date" => format!("当前已是最新版本 {}。", res.current_version),
                                _ => format!("检查更新失败：{}", res.error),
                            };
                            b_c.show(msg, "neutral", Some(6000));
                        });
                    }
                    ContextMenuAction::CancelTurn => {
                        let rt_c = Arc::clone(&rt);
                        h.spawn(async move { rt_c.cancel_current_turn().await });
                    }
                    ContextMenuAction::Quit => {
                        if let Some(ref c) = *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) {
                            c.shutdown();
                        }
                    }
                });
            }
            _ => {}
        })),
        on_ipc_command: Some(Arc::new(move |req, ctrl| {
            // Window-level commands fall through to pet window's built-in handler
            match &req.command {
                PanelCommand::GetState => None,
                PanelCommand::TriggerMotion { group, index } => {
                    snap_for_ipc.lock().unwrap().last_motion = Some(format!("{group}:{index}"));
                    None
                }
                PanelCommand::SetExpression { name } => {
                    snap_for_ipc.lock().unwrap().last_expression = Some(name.clone());
                    None
                }
                PanelCommand::SetStandbyClickThrough { enabled } => {
                    snap_for_ipc.lock().unwrap().standby_click_through = *enabled;
                    rt_for_ipc.set_standby(*enabled);
                    None
                }
                PanelCommand::Shutdown => None,
                PanelCommand::UpdatePetDisplay {
                    size_factor,
                    live2d_scale,
                    live2d_offset_x,
                    live2d_offset_y,
                    fps,
                    ..
                } => {
                    ctrl.apply_display_tuning(
                        *size_factor,
                        *live2d_scale,
                        *live2d_offset_x,
                        *live2d_offset_y,
                        *fps,
                    );
                    {
                        let mut s = snap_for_ipc.lock().unwrap();
                        if let Some(sf) = size_factor {
                            s.size_factor = sf.clamp(0.3, 3.0);
                        }
                        if let Some(ls) = live2d_scale {
                            s.live2d_scale = ls.clamp(0.05, 3.0);
                        }
                        if let Some(ox) = live2d_offset_x {
                            s.live2d_offset[0] = ox.clamp(-1.0, 1.0);
                        }
                        if let Some(oy) = live2d_offset_y {
                            s.live2d_offset[1] = oy.clamp(-1.0, 1.0);
                        }
                        if let Some(f) = fps {
                            s.fps = (*f).clamp(1, 120);
                        }
                    }
                    let snap_clone = Arc::clone(&snap_for_ipc);
                    let reply = rt_for_ipc.handle_ipc_request(req, &rt_handle, move || {
                        snap_clone.lock().unwrap().clone()
                    });
                    Some(reply)
                }
                PanelCommand::SubmitChat {
                    text,
                    motion_group,
                    motion_index,
                    ..
                } => {
                    {
                        let mut s = snap_for_ipc.lock().unwrap();
                        s.last_chat_text = Some(text.clone());
                        s.chat_count = s.chat_count.saturating_add(1);
                        if let Some(g) = motion_group {
                            s.last_motion = Some(format!("{g}:{}", motion_index.unwrap_or(0)));
                        }
                    }
                    ctrl.record_chat(text.clone());
                    let snap_clone = Arc::clone(&snap_for_ipc);
                    let reply = rt_for_ipc.handle_ipc_request(req, &rt_handle, move || {
                        snap_clone.lock().unwrap().clone()
                    });
                    Some(reply)
                }
                _ => {
                    let snap_clone = Arc::clone(&snap_for_ipc);
                    let reply = rt_for_ipc.handle_ipc_request(req, &rt_handle, move || {
                        snap_clone.lock().unwrap().clone()
                    });
                    Some(reply)
                }
            }
        })),
    };

    let res = run_pet_window_with_hooks(pet_cfg, Some(hooks))
        .map_err(|e| format!("pet window error: {e}"));
    // Persist final pet window state on clean shutdown
    {
        let final_snap = gui_snap.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = save_pet_window_state(
            &window_state_path,
            &PetWindowState {
                x: final_snap.window_pos[0],
                y: final_snap.window_pos[1],
                size_factor: final_snap.size_factor,
                standby_click_through: final_snap.standby_click_through,
            },
        );
    }
    bubble.hide();
    drop(tray);
    tokio_rt.block_on(runtime.shutdown());
    res
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::Router;
    use meapet_config::ConfigV2;
    use meapet_protocol::{IpcClient, PanelCommand, PetToPanel};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn cli_parses_doctor_headless_and_gui_flags() {
        let doc = parse_cli_args(["--doctor", "--doctor-format", "json"])
            .unwrap()
            .unwrap();
        assert!(doc.doctor);
        assert_eq!(doc.doctor_format, "json");

        let headless = parse_cli_args([
            "--headless",
            "--ipc-endpoint",
            "ep-1",
            "--exit-after-ms",
            "500",
        ])
        .unwrap()
        .unwrap();
        assert!(headless.headless);
        assert_eq!(headless.ipc_endpoint.as_deref(), Some("ep-1"));
        assert_eq!(headless.exit_after_ms, Some(500));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn headless_desktop_end_to_end_ipc_chat_memory_crud_config_and_doctor() {
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"<MEAPET_SEGMENT><DISPLAY>桌面端全链路联调成功！</DISPLAY><META>{\\\"voice_text\\\":\\\"桌面端全链路联调成功！\\\",\\\"voice_language\\\":\\\"zh-CN\\\",\\\"mood\\\":\\\"happy\\\",\\\"tts_style\\\":\\\"\\\"}</META></MEAPET_SEGMENT><MEAPET_DONE />\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move || async move {
                (
                    StatusCode::OK,
                    [("content-type", "text/event-stream")],
                    sse_body,
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("meapet_desktop_e2e_{ts}"));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        let db_path = dir.join("mea_memory.db");

        let mut cfg = ConfigV2::default();
        cfg.llm.direct.api_base = format!("http://{addr}/v1");
        cfg.llm.direct.api_key = "test-desktop-key".to_string();
        cfg.tts.enabled = false;
        cfg.save(&cfg_path).unwrap();

        let ep = format!("desktop-e2e-{}", std::process::id());
        let ep_bg = ep.clone();
        let cfg_bg = cfg_path.clone();
        let db_bg = db_path.clone();
        let host_thread = std::thread::spawn(move || {
            run_desktop(DesktopCliConfig {
                headless: true,
                config_path: Some(cfg_bg),
                db_path: Some(db_bg),
                ipc_endpoint: Some(ep_bg),
                exit_after_ms: Some(8000),
                enable_audio: false,
                ..DesktopCliConfig::default()
            })
            .unwrap();
        });

        let client =
            IpcClient::connect_with_timeout(&ep, Duration::from_secs(4)).expect("connect desktop");
        let received_events = Arc::new(Mutex::new(Vec::<String>::new()));
        let ev_c = Arc::clone(&received_events);
        client.set_runtime_event_handler(move |kind, _payload| {
            ev_c.lock().unwrap().push(kind);
        });

        // 1. RunDoctor over IPC
        let doc_reply = client
            .send_command_and_wait_reply(PanelCommand::RunDoctor, Duration::from_secs(2))
            .unwrap();
        match doc_reply {
            PetToPanel::JsonResponse { ok, payload, .. } => {
                assert!(ok);
                assert_eq!(payload["overall_ready"], true);
                assert_eq!(payload["memory"]["schema_version"], 7);
            }
            other => panic!("unexpected doctor reply: {other:?}"),
        }

        // 2. Create & List memory over IPC
        let create_reply = client
            .send_command_and_wait_reply(
                PanelCommand::CreateMemory {
                    content: "主人喜欢在深夜写 Rust 代码".to_string(),
                    importance: 4,
                    memory_type: "fact".to_string(),
                    tags: vec!["rust".to_string()],
                    scope: None,
                    emotion: None,
                    entities: Vec::new(),
                    pinned: false,
                    locked: false,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(create_reply, PetToPanel::JsonResponse { ok: true, .. }));

        let list_reply = client
            .send_command_and_wait_reply(
                PanelCommand::ListMemories {
                    page: 1,
                    page_size: 10,
                    query: Some("Rust".to_string()),
                    memory_type: None,
                    scope: None,
                    pinned_only: false,
                    include_inactive: false,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        match list_reply {
            PetToPanel::JsonResponse { ok, payload, .. } => {
                assert!(ok);
                assert_eq!(payload["items"].as_array().unwrap().len(), 1);
            }
            other => panic!("unexpected list reply: {other:?}"),
        }

        // 3. SubmitChat over IPC and wait for live RuntimeEvent stream + timeline persistence
        let chat_reply = client
            .send_command_and_wait_reply(
                PanelCommand::SubmitChat {
                    text: "测试全链路闭环".to_string(),
                    motion_group: None,
                    motion_index: None,
                    attachments: Vec::new(),
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(chat_reply, PetToPanel::CommandAck { ok: true, .. }));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if received_events
                .lock()
                .unwrap()
                .iter()
                .any(|k| k == "turn_finished")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            received_events
                .lock()
                .unwrap()
                .iter()
                .any(|k| k == "bubble_finalize"),
            "expected bubble_finalize push event over IPC"
        );
        assert!(
            received_events
                .lock()
                .unwrap()
                .iter()
                .any(|k| k == "turn_finished"),
            "expected turn_finished push event over IPC"
        );

        let tl_reply = client
            .send_command_and_wait_reply(
                PanelCommand::GetTimeline { limit: Some(10) },
                Duration::from_secs(2),
            )
            .unwrap();
        match tl_reply {
            PetToPanel::JsonResponse { ok, payload, .. } => {
                assert!(ok);
                let turns = payload["turns"].as_array().unwrap();
                assert_eq!(turns.len(), 1);
                assert_eq!(turns[0]["segments"][0]["display_text"], "桌面端全链路联调成功！");
            }
            other => panic!("unexpected timeline reply: {other:?}"),
        }

        // 4. Clean Shutdown over IPC
        let _ = client.send_command_and_wait_reply(PanelCommand::Shutdown, Duration::from_secs(2));
        host_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asset_discovery_matches_upstream_sprite_live2d_and_embedded_fallback() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("meapet_assets_test_{stamp}"));
        let sprites_dir = root.join("sprites");
        let live2d_dir = root.join("live2d").join("model").join("mea_live2d");
        std::fs::create_dir_all(&sprites_dir).unwrap();
        std::fs::create_dir_all(&live2d_dir).unwrap();

        let cli = DesktopCliConfig::default();
        let mut cfg = ConfigV2::default();
        let roots = vec![root.clone()];

        // Empty dirs -> embedded fallback
        let empty = resolve_launch_assets(&cli, &cfg, &roots, true);
        assert!(empty.used_embedded_fallback);
        assert!(empty.sprite_path.is_none());
        assert!(empty.live2d_model_path.is_none());

        // Add upstream sprites: prefers mea01A_001.webp over alphabetically earlier files
        std::fs::write(sprites_dir.join("aaa_other.png"), b"x").unwrap();
        std::fs::write(sprites_dir.join("mea01A_002.webp"), b"x").unwrap();
        std::fs::write(sprites_dir.join("mea01A_001.webp"), b"x").unwrap();
        let sprite_res = resolve_launch_assets(&cli, &cfg, &roots, true);
        assert!(!sprite_res.used_embedded_fallback);
        assert_eq!(
            sprite_res.sprite_path.as_deref(),
            Some(sprites_dir.join("mea01A_001.webp").as_path())
        );
        assert!(sprite_res.live2d_model_path.is_none());

        // Add Live2D model: stays on sprite while live2d.enabled == false, switches when true
        let model_file = live2d_dir.join("mea.model3.json");
        std::fs::write(&model_file, b"{}").unwrap();
        let still_sprite = resolve_launch_assets(&cli, &cfg, &roots, true);
        assert!(still_sprite.live2d_model_path.is_none());

        cfg.live2d.enabled = true;
        let live2d_res = resolve_launch_assets(&cli, &cfg, &roots, true);
        assert_eq!(live2d_res.live2d_model_path.as_deref(), Some(model_file.as_path()));
        assert_eq!(
            live2d_res.sprite_path.as_deref(),
            Some(sprites_dir.join("mea01A_001.webp").as_path())
        );

        // If live2d feature not compiled, gracefully falls back to sprite
        let no_l2d_build = resolve_launch_assets(&cli, &cfg, &roots, false);
        assert!(no_l2d_build.live2d_model_path.is_none());
        assert_eq!(
            no_l2d_build.sprite_path.as_deref(),
            Some(sprites_dir.join("mea01A_001.webp").as_path())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_data_dir_avoids_target_and_collects_workspace_root() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("meapet_portable_test_{stamp}"));
        let fallback = base.join("fallback");
        let target_release = base.join("target").join("release");
        std::fs::create_dir_all(&target_release).unwrap();

        let chosen_portable =
            meapet_config::resolve_portable_data_dir_with(Some(&base), fallback.clone());
        assert_eq!(chosen_portable, base);

        let chosen_target =
            meapet_config::resolve_portable_data_dir_with(Some(&target_release), fallback.clone());
        assert_eq!(chosen_target, fallback);

        let exe = target_release.join("meapet-desktop.exe");
        let roots = collect_asset_search_roots(Some(&fallback), Some(&exe), None);
        assert!(roots.contains(&base), "expected workspace root in search roots: {roots:?}");

        let _ = std::fs::remove_dir_all(&base);
    }
}
