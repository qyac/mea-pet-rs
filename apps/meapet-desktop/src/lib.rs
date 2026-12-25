//! MeaPet Phase 1 MVP desktop host library.
//!
//! Coordinates `meapet-core::AppRuntime`, `meapet-protocol::IpcServer`, `meapet-pet-window`,
//! native system tray (`tray`), and platform-adaptive speech bubble (`bubble`).

pub mod bubble;
pub mod tray;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meapet_core::{run_cli_doctor, AppRuntime, RuntimeEvent, RuntimeOptions};
use meapet_pet_window::{run_pet_window_with_hooks, PetControlHandle, PetWindowConfig, PetWindowHooks};
use meapet_protocol::{default_endpoint_for_pid, IpcServer, PanelCommand, PetSnapshot};

use crate::bubble::{PetAnchor, SpeechBubbleHost};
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

    let rt_opts = RuntimeOptions {
        config_path: cli.config_path.clone(),
        memory_db_path: cli.db_path.clone(),
        renderer_name: if cli.live2d_model_path.is_some() {
            "live2d".to_string()
        } else {
            "png".to_string()
        },
        enable_audio_output: cli.enable_audio,
        ..RuntimeOptions::headless_in_memory()
    };

    let app_runtime = tokio_rt.block_on(AppRuntime::start(rt_opts))?;
    let endpoint = cli
        .ipc_endpoint
        .clone()
        .unwrap_or_else(|| default_endpoint_for_pid(std::process::id()));

    if cli.headless || (cli.sprite_path.is_none() && cli.live2d_model_path.is_none()) {
        run_headless_host(app_runtime, &tokio_rt, &endpoint, cli.exit_after_ms)?;
        return Ok(());
    }

    run_gui_host(app_runtime, &tokio_rt, cli, &endpoint)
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
            };
            match &req.command {
                PanelCommand::SubmitChat {
                    text,
                    motion_group,
                    motion_index,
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
        while let Ok(ev) = rx.recv().await {
            let kind = ev.event_kind().to_string();
            if let Ok(payload) = serde_json::to_value(&ev) {
                srv_for_events.broadcast_runtime_event(kind, payload);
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

    // Start system tray wired to pet window & AppRuntime
    let ctrl_for_tray = Arc::clone(&control_slot);
    let rt_for_tray = Arc::clone(&runtime);
    let handle_for_tray = tokio_rt.handle().clone();
    let _tray = DesktopTray::start("MeaPet · 桌宠运行中", move |action| match action {
        TrayAction::ShowPanel => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap() {
                ctrl.summon_panel("tray_menu");
            }
        }
        TrayAction::ToggleStandbyClickThrough => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap() {
                ctrl.toggle_standby_click_through();
            }
        }
        TrayAction::CancelTurn => {
            let rt = Arc::clone(&rt_for_tray);
            handle_for_tray.spawn(async move { rt.cancel_current_turn().await });
        }
        TrayAction::Quit => {
            if let Some(ref ctrl) = *ctrl_for_tray.lock().unwrap() {
                ctrl.shutdown();
            }
        }
    });

    // Bridge AppRuntime events -> native transparent speech bubble + pet window + IPC panel
    let mut rx = runtime.subscribe();
    let bubble_for_ev = Arc::clone(&bubble);
    let ctrl_for_ev = Arc::clone(&control_slot);
    let ipc_for_ev = Arc::clone(&ipc_slot);
    tokio_rt.spawn(async move {
        while let Ok(ev) = rx.recv().await {
            match &ev {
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
                RuntimeEvent::MoodChanged { mood } => {
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap() {
                        ctrl.set_expression(mood.clone());
                    }
                }
                RuntimeEvent::MotionRequested { group, index } => {
                    if let Some(ref ctrl) = *ctrl_for_ev.lock().unwrap() {
                        ctrl.trigger_motion(group.clone(), Some(*index));
                    }
                }
                RuntimeEvent::TurnCancelled { .. } => {
                    bubble_for_ev.hide();
                }
                _ => {}
            }
            if let Some(ref server) = *ipc_for_ev.lock().unwrap() {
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
    pet_cfg.fps = cli.fps.unwrap_or(30);
    pet_cfg.ipc_enabled = true;
    pet_cfg.ipc_endpoint = Some(endpoint.to_string());
    pet_cfg.panel_bin = cli.panel_bin;

    let rt_handle = tokio_rt.handle().clone();
    let rt_for_ipc = Arc::clone(&runtime);
    let ipc_ready_slot = Arc::clone(&ipc_slot);
    let ctrl_ready_slot = Arc::clone(&control_slot);
    let bubble_for_geom = Arc::clone(&bubble);
    let snap_for_geom = Arc::clone(&gui_snap);
    let snap_for_ipc = Arc::clone(&gui_snap);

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
                    None
                }
                PanelCommand::Shutdown => None,
                PanelCommand::SubmitChat {
                    text,
                    motion_group,
                    motion_index,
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
    bubble.hide();
    drop(_tray);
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
                assert_eq!(payload["memory"]["schema_version"], 6);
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
