//! MeaPet Phase 1 MVP desktop host library.
//!
//! Coordinates `meapet-core::AppRuntime`, `meapet-protocol::IpcServer`, `meapet-pet-window`,
//! native system tray (`tray`), and platform-adaptive speech bubble (`bubble`).

pub mod bubble;
pub mod context_menu;
pub mod region_select;
pub mod tray;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meapet_config::{
    clamp_position_to_work_areas, load_pet_window_state, save_pet_window_state,
    state_path_for_config, PetWindowState, ScreenRect, PET_WINDOW_STATE_FILENAME,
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

/// Parsed CLI options for `meapet-desktop`.
#[derive(Clone, Debug, Default)]
pub struct DesktopCliConfig {
    pub doctor: bool,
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
        "meapet-desktop — MeaPet Phase 1 MVP Desktop Host\n\
         \n\
         USAGE:\n\
           meapet-desktop [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --doctor                   Run unified honest diagnostics across config, memory, backend, MCP, TTS, and audio\n\
           --doctor-format <json|text> Output format for --doctor (default: json)\n\
           --headless                 Run AppRuntime + local IPC server without opening GUI windows\n\
           --config <PATH>            Path to config.json (auto-migrates v1 -> v2 with config.v1.bak.json)\n\
           --db <PATH>                Path to mea_memory.db (Schema v6 compatible, auto-backs up before upgrade)\n\
           --ipc-endpoint <NAME>      Local Named Pipe / Unix Socket IPC endpoint name\n\
           --sprite <PATH>            PNG/WebP sprite for native transparent pet window\n\
           --live2d <MODEL3.JSON>     Live2D model (requires --features live2d)\n\
           --panel-bin <PATH>         Explicit path to meapet-panel executable\n\
           --width <PX>               Target pet window width\n\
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

    let is_gui = !cli.headless && (cli.sprite_path.is_some() || cli.live2d_model_path.is_some());
    let vision_service = if is_gui {
        build_gui_vision_service()
    } else {
        Arc::new(VisionService::headless_default())
    };

    let rt_opts = RuntimeOptions {
        config_path: cli.config_path.clone(),
        memory_db_path: cli.db_path.clone(),
        renderer_name: if cli.live2d_model_path.is_some() {
            "live2d".to_string()
        } else {
            "png".to_string()
        },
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

    run_gui_host(app_runtime, &tokio_rt, cli, &endpoint)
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

    let render_mode = if cli.live2d_model_path.is_some() {
        "live2d"
    } else {
        "sprite"
    };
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

    if let Some(limit_ms) = cli.exit_after_ms {
        let ctrl_for_timer = Arc::clone(&control_slot);
        tokio_rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(limit_ms)).await;
            for _ in 0..40 {
                if let Some(ctrl) = ctrl_for_timer.lock().unwrap().clone() {
                    ctrl.shutdown();
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
    }

    let mut pet_cfg = if let Some(model) = cli.live2d_model_path {
        PetWindowConfig::new_live2d(model, cli.sprite_path)
    } else {
        PetWindowConfig::new(cli.sprite_path.expect("checked above"))
    };
    pet_cfg.width = cli.width;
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
        let est_w = cli.width.unwrap_or(280);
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
    let state_path_for_ev = window_state_path.clone();
    let state_path_for_standby = window_state_path.clone();
    let handle_for_pet_ev = tokio_rt.handle().clone();

    let hooks = PetWindowHooks {
        on_ipc_ready: Some(Arc::new(move |server| {
            *ipc_ready_slot.lock().unwrap() = Some(server);
        })),
        on_control_ready: Some(Arc::new(move |ctrl| {
            *ctrl_ready_slot.lock().unwrap() = Some(ctrl);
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
                let _ = rt_for_pet_ev.trigger_pet_interaction(zone.as_str());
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
                        let _ = rt.trigger_pet_interaction("upper");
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
}
