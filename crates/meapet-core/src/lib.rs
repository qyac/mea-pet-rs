//! Headless `AppRuntime` orchestrating the complete Phase 1 MVP loop:
//! `ConfigV2` + `MemoryStore` + `CapabilityRegistry` + `DirectClient` / `AgentLinkClient`
//! + `CompanionMcpServer` + `MeaPetOutputStreamParser` + `TurnPresentation`
//! + `GenerationGuard` + `TtsRouter` + `AudioPlayer` + unified `--doctor --doctor-format json`.
//!
//! Strictly UI-free: zero `winit`, `tauri`, OpenGL, or WebView dependencies.

pub mod doctor;
pub mod events;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use meapet_agent::{AgentChatSubmit, AgentConnectionState, AgentLinkClient, AgentLinkConfig, AgentTurnEvent};
use meapet_audio::{probe_audio_output, AudioPlayer};
use meapet_config::{generate_hex_id, ConfigV2};
use meapet_conversation::{
    build_output_protocol_prompt, GenerationGuard, MeaPetOutputStreamParser, PresentationAction,
    PresentationInput, TurnPresentation, TurnToken,
};
use meapet_direct::{
    CanonicalChatRequest, CanonicalMessage, DirectClient, DirectClientConfig, DirectProtocol,
    DirectStreamEvent,
};
use meapet_mcp::{CompanionMcpServer, McpServerConfig};
use meapet_memory::{MemoryStore, SUMMARIZED_CHAT_RETENTION_DAYS};
use meapet_protocol::{
    builtin_tool_definitions, make_pong, CapabilityRegistry, CompanionState, ConversationKey,
    ErrorCategory, FrontendCapabilities, PanelCommand, PanelToPet, PetSnapshot, PetToPanel,
    ReplySegment, SystemTimelineEntry, ToolErrorCode, ToolExecutionError, TurnStatus,
    TurnTranscript,
};
use meapet_tts::{non_empty_path, MimoTtsConfig, TtsEngineKind, TtsRouter, TtsRouterConfig};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

pub use doctor::{BackendDoctorStatus, ConfigDoctorReport, DoctorReport, McpDoctorStatus};
pub use events::RuntimeEvent;

const PROACTIVE_QUEUE_CAP: usize = 16;

/// Startup options for [`AppRuntime`].
#[derive(Clone, Debug, Default)]
pub struct RuntimeOptions {
    pub config_path: Option<PathBuf>,
    pub memory_db_path: Option<PathBuf>,
    pub renderer_name: String,
    pub supported_moods: Vec<String>,
    pub supported_motions: Vec<String>,
    pub enable_audio_output: bool,
}

impl RuntimeOptions {
    pub fn headless_in_memory() -> Self {
        Self {
            config_path: None,
            memory_db_path: None,
            renderer_name: "png".to_string(),
            supported_moods: default_moods(),
            supported_motions: vec!["Idle:0".to_string(), "Angry:0".to_string()],
            enable_audio_output: false,
        }
    }
}

fn default_moods() -> Vec<String> {
    vec![
        "neutral",
        "happy",
        "curious",
        "surprised",
        "annoyed",
        "sad",
        "shy",
        "angry",
        "soft",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn unix_now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Core headless application runtime owning configuration, memory, backends, TTS/audio, and events.
pub struct AppRuntime {
    config_path: Option<PathBuf>,
    migrated_config_backup: Option<PathBuf>,
    config: RwLock<ConfigV2>,
    memory: Arc<MemoryStore>,
    registry: Arc<CapabilityRegistry>,
    generation: Arc<GenerationGuard>,
    tts: RwLock<Arc<TtsRouter>>,
    audio: Mutex<Option<Arc<AudioPlayer>>>,
    agent_client: Mutex<Option<Arc<AgentLinkClient>>>,
    mcp_server: Mutex<Option<CompanionMcpServer>>,
    mcp_last_error: Mutex<Option<String>>,
    event_tx: broadcast::Sender<RuntimeEvent>,
    capabilities: RwLock<FrontendCapabilities>,
    companion_state: RwLock<CompanionState>,
    proactive_queue: Mutex<VecDeque<Vec<ReplySegment>>>,
    busy: AtomicBool,
    turn_counter: AtomicU64,
    active_turn_id: Mutex<Option<String>>,
}

impl AppRuntime {
    /// Initializes `AppRuntime`, migrating v1 config / v<6 SQLite DB safely with backups.
    pub async fn start(opts: RuntimeOptions) -> Result<Arc<Self>, String> {
        let (mut config, migrated_backup, _notes) = match opts.config_path.as_deref() {
            Some(path) => ConfigV2::load_or_migrate(path)?,
            None => (ConfigV2::default(), None, Vec::new()),
        };

        let ids_generated = config.ensure_runtime_ids();
        if ids_generated {
            if let Some(ref p) = opts.config_path {
                let _ = config.save(p);
            }
        }

        let memory = match opts.memory_db_path.as_deref() {
            Some(path) => Arc::new(MemoryStore::open(path)?),
            None => Arc::new(MemoryStore::open_in_memory()?),
        };
        let _ = memory.lifecycle_maintenance(SUMMARIZED_CHAT_RETENTION_DAYS);

        let tts_router = Arc::new(build_tts_router(&config));
        let audio_player = if opts.enable_audio_output {
            match AudioPlayer::with_hangover_ms(config.audio.echo_gate_tail_ms) {
                Ok(player) => {
                    player.set_volume_percent(config.audio.tts_volume_percent);
                    Some(Arc::new(player))
                }
                Err(_) => None,
            }
        } else {
            None
        };

        let renderer = if opts.renderer_name.trim().is_empty() {
            if config.live2d.enabled {
                "live2d".to_string()
            } else {
                "png".to_string()
            }
        } else {
            opts.renderer_name.clone()
        };
        let moods = if opts.supported_moods.is_empty() {
            default_moods()
        } else {
            opts.supported_moods.clone()
        };
        let motions = if opts.supported_motions.is_empty() {
            vec!["Idle:0".to_string()]
        } else {
            opts.supported_motions.clone()
        };

        let caps = FrontendCapabilities::new(
            renderer,
            moods,
            motions,
            tts_router.is_enabled(),
            tts_router.supported_languages(),
            true,
            true,
        );

        let tier = memory.get_affection_tier();
        let companion_state = CompanionState {
            affection_level: tier.label.to_string(),
            character_state: "idle".to_string(),
            current_mood: "neutral".to_string(),
            busy: false,
        };

        let (event_tx, _) = broadcast::channel(256);
        let runtime = Arc::new(Self {
            config_path: opts.config_path,
            migrated_config_backup: migrated_backup,
            config: RwLock::new(config),
            memory,
            registry: Arc::new(CapabilityRegistry::new()),
            generation: Arc::new(GenerationGuard::new()),
            tts: RwLock::new(tts_router),
            audio: Mutex::new(audio_player),
            agent_client: Mutex::new(None),
            mcp_server: Mutex::new(None),
            mcp_last_error: Mutex::new(None),
            event_tx,
            capabilities: RwLock::new(caps),
            companion_state: RwLock::new(companion_state),
            proactive_queue: Mutex::new(VecDeque::with_capacity(PROACTIVE_QUEUE_CAP)),
            busy: AtomicBool::new(false),
            turn_counter: AtomicU64::new(1),
            active_turn_id: Mutex::new(None),
        });

        runtime.register_builtin_capabilities()?;
        runtime.rebuild_backends().await;
        Ok(runtime)
    }

    /// Subscribes to live [`RuntimeEvent`] updates.
    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.event_tx.subscribe()
    }

    pub fn memory(&self) -> &Arc<MemoryStore> {
        &self.memory
    }

    pub fn registry(&self) -> &Arc<CapabilityRegistry> {
        &self.registry
    }

    pub fn config_snapshot(&self) -> ConfigV2 {
        self.config.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn capabilities_snapshot(&self) -> FrontendCapabilities {
        self.capabilities
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn companion_state_snapshot(&self) -> CompanionState {
        let mut st = self
            .companion_state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        st.busy = self.busy.load(Ordering::Acquire);
        st.affection_level = self.memory.get_affection_tier().label.to_string();
        st
    }

    pub fn current_conversation_key(&self) -> ConversationKey {
        let cfg = self.config_snapshot();
        if cfg.llm.mode == "agent" {
            ConversationKey::new("agent", cfg.llm.agent.kind, cfg.llm.agent.session_id)
        } else {
            ConversationKey::new("direct", cfg.llm.direct.protocol, "default")
        }
    }

    fn emit(&self, ev: RuntimeEvent) {
        let _ = self.event_tx.send(ev);
    }

    /// Registers the 4 unified capabilities (`meapet_say`, `meapet_express`, `meapet_get_state`,
    /// `meapet_capture_screen`) once in [`CapabilityRegistry`].
    fn register_builtin_capabilities(self: &Arc<Self>) -> Result<(), String> {
        let defs = builtin_tool_definitions();
        for def in defs {
            let rt = Arc::downgrade(self);
            let name = def.name.clone();
            self.registry.register(
                def,
                Arc::new(move |inv| {
                    let Some(runtime) = rt.upgrade() else {
                        return Err(ToolExecutionError::new(
                            ToolErrorCode::ExecutionFailed,
                            "MeaPet 运行时已停止。",
                            false,
                        ));
                    };
                    match name.as_str() {
                        "meapet_get_state" => Ok(json!({
                            "frontend_capabilities": runtime.capabilities_snapshot(),
                            "companion_state": runtime.companion_state_snapshot(),
                        })),
                        "meapet_express" => runtime.handle_tool_express(&inv.arguments),
                        "meapet_say" => runtime.handle_tool_say(&inv.arguments),
                        "meapet_capture_screen" => Ok(json!({
                            "status": "consent_required",
                            "available": false,
                            "safe_message": "屏幕截图需本机隐私确认，Phase 1 默认关闭且不落盘。",
                        })),
                        _ => Err(ToolExecutionError::new(
                            ToolErrorCode::ToolUnavailable,
                            "未知工具。",
                            false,
                        )),
                    }
                }),
            )?;
        }
        Ok(())
    }

    fn handle_tool_express(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, ToolExecutionError> {
        let caps = self.capabilities_snapshot();
        let mood = args
            .get("mood")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let motion = args
            .get("motion")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        if mood.is_empty() && motion.is_empty() {
            return Err(ToolExecutionError::new(
                ToolErrorCode::InvalidArguments,
                "mood 与 motion 不能同时为空。",
                false,
            ));
        }

        if !mood.is_empty() && !caps.supported_moods.iter().any(|m| m == &mood) {
            return Ok(json!({
                "status": "unsupported",
                "field": "mood",
                "requested": mood,
            }));
        }
        if !motion.is_empty() && !caps.supported_motions.iter().any(|m| m == &motion) {
            return Ok(json!({
                "status": "unsupported",
                "field": "motion",
                "requested": motion,
            }));
        }

        if !mood.is_empty() {
            self.companion_state
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .current_mood = mood.clone();
            self.emit(RuntimeEvent::MoodChanged { mood: mood.clone() });
        }
        if !motion.is_empty() {
            let (group, index) = match motion.split_once(':') {
                Some((g, i)) => (g.trim().to_string(), i.trim().parse::<i32>().unwrap_or(0)),
                None => (motion.clone(), 0),
            };
            self.emit(RuntimeEvent::MotionRequested { group, index });
        }

        Ok(json!({
            "status": "applied",
            "mood": mood,
            "motion": motion,
        }))
    }

    fn handle_tool_say(
        self: &Arc<Self>,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, ToolExecutionError> {
        let raw_segments = args
            .get("segments")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ToolExecutionError::new(
                    ToolErrorCode::InvalidArguments,
                    "segments 必须是非空数组。",
                    false,
                )
            })?;
        if raw_segments.is_empty() {
            return Err(ToolExecutionError::new(
                ToolErrorCode::InvalidArguments,
                "segments 至少包含一个分段。",
                false,
            ));
        }

        let mut parsed = Vec::with_capacity(raw_segments.len());
        for (idx, item) in raw_segments.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                return Err(ToolExecutionError::new(
                    ToolErrorCode::InvalidArguments,
                    "segments 元素必须是对象。",
                    false,
                ));
            };
            let mut provided = Vec::new();
            for field in [
                "display_text",
                "voice_text",
                "voice_language",
                "mood",
                "tts_style",
            ] {
                if obj.contains_key(field) {
                    provided.push(field);
                }
            }
            let get_s = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let seg = ReplySegment::with_provided_fields(
                get_s("display_text"),
                get_s("voice_text"),
                get_s("voice_language"),
                get_s("mood"),
                get_s("tts_style"),
                idx,
                provided,
            );
            let missing = seg.missing_required_fields();
            if !missing.is_empty() {
                return Err(ToolExecutionError::new(
                    ToolErrorCode::InvalidArguments,
                    format!("第 {idx} 段缺少必需字段: {}", missing.join(", ")),
                    false,
                ));
            }
            parsed.push(seg);
        }

        let is_busy = self.busy.load(Ordering::Acquire);
        if is_busy {
            let mut q = self
                .proactive_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if q.len() >= PROACTIVE_QUEUE_CAP {
                q.pop_front();
            }
            q.push_back(parsed);
            return Ok(json!({"status": "queued", "deferred": true}));
        }

        // Present immediately in a background task
        let rt = Arc::clone(self);
        let token = self.generation.begin_next();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                rt.present_proactive_segments(parsed, token).await;
            });
        }
        Ok(json!({"status": "queued", "deferred": false}))
    }

    async fn present_proactive_segments(
        self: &Arc<Self>,
        segments: Vec<ReplySegment>,
        token: TurnToken,
    ) {
        let cfg = self.config_snapshot();
        let turn_id = format!(
            "proactive-{}",
            self.turn_counter.fetch_add(1, Ordering::Relaxed)
        );
        let min_ms = cfg.bubble_duration_ms.reply;
        let tts = self.tts.read().unwrap_or_else(|e| e.into_inner()).clone();
        for seg in segments {
            if token.is_cancelled() {
                return;
            }
            self.present_single_segment(&turn_id, seg, min_ms, &tts, &token)
                .await;
        }
    }

    /// Rebuilds the active backend (Agent Link v1 or Direct) and Companion MCP server.
    async fn rebuild_backends(self: &Arc<Self>) {
        // Shut down existing Agent Link & MCP server first
        if let Some(old_agent) = self
            .agent_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            old_agent.shutdown();
        }
        if let Some(old_mcp) = self
            .mcp_server
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            old_mcp.shutdown();
        }
        *self
            .mcp_last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;

        let mut cfg = self.config_snapshot();
        let new_tts = Arc::new(build_tts_router(&cfg));
        {
            let mut tts_guard = self.tts.write().unwrap_or_else(|e| e.into_inner());
            tts_guard.stop_workers();
            *tts_guard = Arc::clone(&new_tts);
        }
        {
            let mut caps = self.capabilities.write().unwrap_or_else(|e| e.into_inner());
            caps.tts_enabled = new_tts.is_enabled();
            caps.tts_languages = new_tts.supported_languages();
        }
        if let Some(ref player) = *self.audio.lock().unwrap_or_else(|e| e.into_inner()) {
            player.set_volume_percent(cfg.audio.tts_volume_percent);
            player.echo_gate().set_hangover_ms(cfg.audio.echo_gate_tail_ms);
        }

        // Start Agent Link v1 when mode == "agent" && kind == "agent_link"
        let is_agent_link =
            cfg.llm.mode == "agent" && cfg.llm.agent.kind.eq_ignore_ascii_case("agent_link");
        if is_agent_link {
            let al_cfg = AgentLinkConfig {
                base_url: cfg.llm.agent.base_url.clone(),
                auth_token: cfg.llm.agent.resolved_auth_token(),
                device_id: cfg.llm.agent.device_id.clone(),
                session_id: cfg.llm.agent.session_id.clone(),
                client_version: env!("CARGO_PKG_VERSION").to_string(),
                allow_insecure_ws: cfg.llm.agent.allow_insecure_ws,
                verify_tls: cfg.llm.agent.tls.verify,
                ca_file: cfg.llm.agent.tls.ca_file.clone(),
                timeout_seconds: cfg.llm.agent.timeout_seconds,
                extensions: cfg.llm.agent.extensions.clone(),
            };
            if let Ok(client) = AgentLinkClient::start(al_cfg, Arc::clone(&self.registry)) {
                *self.agent_client.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Arc::new(client));
            }
        }

        // Start Companion MCP ONLY when enabled AND not using Agent Link (`docs/backend-and-control.md` §3.4)
        if cfg.agent_control.enabled && !is_agent_link {
            if cfg.agent_control.resolved_auth_token().is_empty() {
                // Auto-generate >= 32 char high-entropy token and persist back to config
                let generated = generate_hex_id(24); // 48 hex chars
                cfg.agent_control.auth_token = generated;
                *self.config.write().unwrap_or_else(|e| e.into_inner()) = cfg.clone();
                if let Some(ref p) = self.config_path {
                    let _ = cfg.save(p);
                }
            }
            let mcp_cfg = McpServerConfig {
                listen_host: cfg.agent_control.listen_host.clone(),
                port: cfg.agent_control.port,
                allowed_agent_ip: cfg.agent_control.allowed_agent_ip.clone(),
                auth_token: cfg.agent_control.resolved_auth_token(),
                allow_insecure_http: cfg.agent_control.allow_insecure_http,
                cert_file: cfg.agent_control.cert_file.clone(),
                key_file: cfg.agent_control.key_file.clone(),
                ca_file: cfg.agent_control.ca_file.clone(),
                ..McpServerConfig::default()
            };
            match CompanionMcpServer::start(mcp_cfg, Arc::clone(&self.registry)).await {
                Ok(server) => {
                    *self.mcp_server.lock().unwrap_or_else(|e| e.into_inner()) = Some(server);
                }
                Err(reason) => {
                    *self
                        .mcp_last_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(reason);
                }
            }
        }
    }

    /// Hot-reloads `ConfigV2`: cancels active generation, saves without expanding `$ENV`,
    /// and rebuilds the single active backend & MCP server (`docs/backend-and-control.md` §1).
    pub async fn reload_config(self: &Arc<Self>, mut new_cfg: ConfigV2) -> Result<(), String> {
        self.cancel_current_turn().await;
        new_cfg.ensure_runtime_ids();
        if let Some(ref p) = self.config_path {
            new_cfg.save(p)?;
        }
        let mode = new_cfg.llm.mode.clone();
        let backend_label = if mode == "agent" {
            new_cfg.llm.agent.kind.clone()
        } else {
            new_cfg.llm.direct.protocol.clone()
        };
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = new_cfg;
        self.rebuild_backends().await;
        self.emit(RuntimeEvent::ConfigReloaded {
            mode,
            backend_label,
        });
        Ok(())
    }

    /// Updates TTS playback volume (`0..=100%`) live and updates config in memory.
    pub fn set_tts_volume_percent(&self, percent: u8) {
        let clamped = percent.min(100);
        self.config
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .audio
            .tts_volume_percent = clamped;
        if let Some(ref player) = *self.audio.lock().unwrap_or_else(|e| e.into_inner()) {
            player.set_volume_percent(clamped);
        }
    }

    /// Cancels any active turn, stops audio immediately, and sends `chat.cancel` in Agent mode.
    pub async fn cancel_current_turn(&self) {
        self.generation.cancel_active();
        if let Some(ref player) = *self.audio.lock().unwrap_or_else(|e| e.into_inner()) {
            player.stop();
        }
        let turn_id = self
            .active_turn_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(tid) = turn_id {
            let agent = self
                .agent_client
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(client) = agent {
                client.cancel_chat(&tid).await;
            }
            self.emit(RuntimeEvent::TurnCancelled { turn_id: tid });
        }
        self.busy.store(false, Ordering::Release);
    }

    /// Starts a new conversation turn asynchronously and returns its `turn_id`.
    pub fn submit_chat(
        self: &Arc<Self>,
        user_text: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<String, String> {
        let clean = user_text.into().trim().to_string();
        if clean.is_empty() {
            return Err("对话内容不能为空。".to_string());
        }
        let source = source.into();
        let token = self.generation.begin_next();
        if let Some(ref player) = *self.audio.lock().unwrap_or_else(|e| e.into_inner()) {
            player.stop();
        }

        let seq = self.turn_counter.fetch_add(1, Ordering::Relaxed);
        let turn_id = format!("turn-{seq}");
        *self
            .active_turn_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(turn_id.clone());
        self.busy.store(true, Ordering::Release);

        let rt = Arc::clone(self);
        let tid = turn_id.clone();
        tokio::spawn(async move {
            rt.execute_turn(tid, clean, source, token).await;
        });

        Ok(turn_id)
    }

    async fn execute_turn(
        self: &Arc<Self>,
        turn_id: String,
        user_text: String,
        source: String,
        token: TurnToken,
    ) {
        let cfg = self.config_snapshot();
        let mode = cfg.llm.mode.clone();
        let conv_key = self.current_conversation_key();
        let created_at = unix_now_f64();

        self.emit(RuntimeEvent::TurnStarted {
            turn_id: turn_id.clone(),
            user_text: user_text.clone(),
            mode: mode.clone(),
        });

        let mut system_entries: Vec<SystemTimelineEntry> = Vec::new();
        let caps = self.capabilities_snapshot();
        let tts_router = self.tts.read().unwrap_or_else(|e| e.into_inner()).clone();
        let tts_enabled = tts_router.is_enabled() && cfg.tts.sync_with_audio;
        let min_bubble_ms = cfg.bubble_duration_ms.reply;

        let mut parser = MeaPetOutputStreamParser::new();
        let mut presentation = TurnPresentation::new(
            tts_enabled,
            min_bubble_ms,
            &caps.supported_moods,
            cfg.tts.sentence_streaming,
        );

        let turn_outcome: Result<(), (ErrorCategory, String)> = if mode == "agent" {
            self.run_agent_turn(
                &cfg,
                &turn_id,
                &user_text,
                &caps,
                &token,
                &mut parser,
                &mut presentation,
                &mut system_entries,
                &tts_router,
            )
            .await
        } else {
            self.run_direct_turn(
                &cfg,
                &turn_id,
                &user_text,
                &caps,
                &token,
                &mut parser,
                &mut presentation,
                &tts_router,
            )
            .await
        };

        let updated_at = unix_now_f64();
        match turn_outcome {
            Ok(()) if token.is_active() => {
                let parsed = parser.close(tts_enabled);
                let segments = if parsed.segments.is_empty() {
                    vec![ReplySegment::new(
                        "（未生成有效回复内容）",
                        "",
                        "",
                        "neutral",
                        "",
                        0,
                    )]
                } else {
                    parsed.segments.clone()
                };

                // If plain-text fallback wasn't streamed as XML segments, present them cleanly now
                if parsed.source_format != "meapet" {
                    for seg in &segments {
                        if token.is_cancelled() {
                            break;
                        }
                        self.present_single_segment(&turn_id, seg.clone(), min_bubble_ms, &tts_router, &token)
                            .await;
                    }
                } else {
                    let finish_actions = presentation.consume(PresentationInput::TurnCompleted {
                        turn_id: turn_id.clone(),
                        result: parsed,
                    });
                    self.dispatch_presentation_actions(
                        &turn_id,
                        finish_actions,
                        &mut presentation,
                        &tts_router,
                        &token,
                    )
                    .await;
                }

                // Persist terminal turn transcript & update Direct mode memory/affection
                let transcript = TurnTranscript {
                    conversation_key: conv_key,
                    turn_id: turn_id.clone(),
                    source,
                    user_text: user_text.clone(),
                    segments: segments.clone(),
                    system_entries,
                    file_attachments: Vec::new(),
                    created_at,
                    updated_at,
                    status: TurnStatus::Complete,
                    error_text: String::new(),
                };
                let _ = self
                    .memory
                    .save_conversation_turn(&transcript, cfg.ui.timeline_turns);

                if mode == "direct" {
                    let _ = self.memory.add_chat("user", &user_text, "neutral");
                    let joined: String = segments
                        .iter()
                        .map(|s| s.display_text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let last_mood = segments
                        .last()
                        .map(|s| s.mood.as_str())
                        .unwrap_or("neutral");
                    let _ = self.memory.add_chat("mea", &joined, last_mood);
                    if let Ok(milestone) = self.memory.add_affection(1) {
                        let aff = self.memory.get_affection();
                        let tier = self.memory.get_affection_tier();
                        self.emit(RuntimeEvent::AffectionChanged {
                            affection: aff,
                            tier: tier.label.to_string(),
                            milestone_line: milestone.map(String::from),
                        });
                    }
                }

                self.emit(RuntimeEvent::TurnFinished {
                    turn_id: turn_id.clone(),
                    mode,
                });
            }
            Ok(()) => {
                // Cancelled before completion
                let transcript = TurnTranscript {
                    conversation_key: conv_key,
                    turn_id: turn_id.clone(),
                    source,
                    user_text,
                    segments: Vec::new(),
                    system_entries,
                    file_attachments: Vec::new(),
                    created_at,
                    updated_at,
                    status: TurnStatus::Cancelled,
                    error_text: String::new(),
                };
                let _ = self
                    .memory
                    .save_conversation_turn(&transcript, cfg.ui.timeline_turns);
                self.emit(RuntimeEvent::TurnCancelled { turn_id });
            }
            Err((ErrorCategory::Cancelled, _)) => {
                let transcript = TurnTranscript {
                    conversation_key: conv_key,
                    turn_id: turn_id.clone(),
                    source,
                    user_text,
                    segments: Vec::new(),
                    system_entries,
                    file_attachments: Vec::new(),
                    created_at,
                    updated_at,
                    status: TurnStatus::Cancelled,
                    error_text: String::new(),
                };
                let _ = self
                    .memory
                    .save_conversation_turn(&transcript, cfg.ui.timeline_turns);
                self.emit(RuntimeEvent::TurnCancelled { turn_id });
            }
            Err((category, safe_message)) => {
                let transcript = TurnTranscript {
                    conversation_key: conv_key,
                    turn_id: turn_id.clone(),
                    source,
                    user_text,
                    segments: Vec::new(),
                    system_entries,
                    file_attachments: Vec::new(),
                    created_at,
                    updated_at,
                    status: TurnStatus::Error,
                    error_text: safe_message.clone(),
                };
                let _ = self
                    .memory
                    .save_conversation_turn(&transcript, cfg.ui.timeline_turns);
                self.emit(RuntimeEvent::TurnFailed {
                    turn_id,
                    category,
                    safe_message,
                });
            }
        }

        if token.is_active() {
            *self
                .active_turn_id
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.busy.store(false, Ordering::Release);

            // Drain any deferred proactive speech queued during the user turn
            let next_proactive = self
                .proactive_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front();
            if let Some(segs) = next_proactive {
                let rt = Arc::clone(self);
                let proactive_tok = self.generation.begin_next();
                tokio::spawn(async move {
                    rt.present_proactive_segments(segs, proactive_tok).await;
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_direct_turn(
        &self,
        cfg: &ConfigV2,
        turn_id: &str,
        user_text: &str,
        caps: &FrontendCapabilities,
        token: &TurnToken,
        parser: &mut MeaPetOutputStreamParser,
        presentation: &mut TurnPresentation,
        tts_router: &Arc<TtsRouter>,
    ) -> Result<(), (ErrorCategory, String)> {
        let protocol = DirectProtocol::parse(&cfg.llm.direct.protocol)
            .map_err(|e| (e.category, e.safe_message))?;
        let mut client_cfg = DirectClientConfig::new(
            protocol,
            &cfg.llm.direct.api_base,
            cfg.llm.direct.resolved_api_key(),
        )
        .map_err(|e| (e.category, e.safe_message))?;
        client_cfg.timeout_seconds = cfg.llm.direct.timeout_seconds;
        client_cfg.verify_tls = cfg.llm.direct.verify_tls;
        client_cfg.ca_file = cfg.llm.direct.ca_file.clone();
        client_cfg.extra_headers = cfg.llm.direct.extra_headers.clone();

        let client = DirectClient::new(client_cfg).map_err(|e| (e.category, e.safe_message))?;

        let ctx_prompt = self
            .memory
            .build_context_prompt(user_text)
            .unwrap_or_default();
        let format_prompt = build_output_protocol_prompt(caps, &cfg.character.name);
        let full_system = format!("{format_prompt}\n\n{ctx_prompt}");

        let mut req = CanonicalChatRequest::new(
            cfg.llm.direct.model.clone(),
            vec![
                CanonicalMessage::text("system", full_system),
                CanonicalMessage::text("user", user_text),
            ],
        );
        req.temperature = cfg.llm.direct.temperature;
        req.max_tokens = cfg.llm.direct.max_tokens;

        let (tx, mut rx) = mpsc::channel(64);
        let cancel = token.cancellation_token();
        let stream_task = tokio::spawn(async move { client.stream_into(&req, cancel, &tx).await });

        while let Some(item) = rx.recv().await {
            if token.is_cancelled() {
                return Err((ErrorCategory::Cancelled, "回合已取消。".to_string()));
            }
            match item {
                Ok(DirectStreamEvent::TextDelta(delta)) => {
                    if let Ok(parse_events) = parser.feed(&delta) {
                        for pev in parse_events {
                            let acts = presentation.consume(PresentationInput::Stream(pev));
                            self.dispatch_presentation_actions(
                                turn_id,
                                acts,
                                presentation,
                                tts_router,
                                token,
                            )
                            .await;
                        }
                    }
                    if parser.overflowed() {
                        token.cancel();
                        return Err((
                            ErrorCategory::Protocol,
                            "模型输出长度超过安全上限，已中止本轮。".to_string(),
                        ));
                    }
                }
                Ok(DirectStreamEvent::ReasoningDelta(_)) | Ok(DirectStreamEvent::Usage(_)) => {
                    // Reasoning NEVER enters bubbles, TTS, or timeline text!
                }
                Ok(DirectStreamEvent::StreamDone { .. }) => break,
                Err(err) => return Err((err.category, err.safe_message)),
            }
        }

        match stream_task.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err((err.category, err.safe_message)),
            Err(_) => Err((ErrorCategory::InternalError, "直连请求任务异常中止。".to_string())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_agent_turn(
        &self,
        cfg: &ConfigV2,
        turn_id: &str,
        user_text: &str,
        caps: &FrontendCapabilities,
        token: &TurnToken,
        parser: &mut MeaPetOutputStreamParser,
        presentation: &mut TurnPresentation,
        system_entries: &mut Vec<SystemTimelineEntry>,
        tts_router: &Arc<TtsRouter>,
    ) -> Result<(), (ErrorCategory, String)> {
        let client = self
            .agent_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                (
                    ErrorCategory::Connection,
                    "Agent Link 客户端未启动，请检查配置。".to_string(),
                )
            })?;

        client
            .wait_online(Duration::from_secs(10))
            .await
            .map_err(|msg| (ErrorCategory::Connection, msg))?;

        let format_prompt = build_output_protocol_prompt(caps, &cfg.character.name);
        let full_content = format!("{format_prompt}\n\n用户消息：{user_text}");

        let mut rx = client
            .submit_chat(AgentChatSubmit {
                turn_id: turn_id.to_string(),
                content: full_content,
                user_text: user_text.to_string(),
                history: Vec::new(),
                frontend_context: json!({
                    "frontend_capabilities": caps,
                    "companion_state": self.companion_state_snapshot(),
                }),
                attachments: Vec::new(),
            })
            .await
            .map_err(|msg| (ErrorCategory::Connection, msg))?;

        let mut received_any_delta = false;
        let cancel_tok = token.cancellation_token();
        loop {
            let next_ev = tokio::select! {
                _ = cancel_tok.cancelled() => {
                    client.cancel_chat(turn_id).await;
                    return Err((ErrorCategory::Cancelled, "回合已取消。".to_string()));
                }
                ev = rx.recv() => ev,
            };
            let Some(ev) = next_ev else {
                break;
            };
            match ev {
                AgentTurnEvent::Accepted { safe_text } => {
                    system_entries.push(SystemTimelineEntry {
                        state: "accepted".to_string(),
                        safe_text: safe_text.clone(),
                        created_at: unix_now_f64(),
                    });
                    self.emit(RuntimeEvent::StatusUpdate {
                        state: "accepted".to_string(),
                        safe_text,
                    });
                }
                AgentTurnEvent::ToolStatus(status) => {
                    system_entries.push(SystemTimelineEntry {
                        state: status.state.clone(),
                        safe_text: status.safe_text.clone(),
                        created_at: unix_now_f64(),
                    });
                    self.emit(RuntimeEvent::StatusUpdate {
                        state: status.state,
                        safe_text: status.safe_text,
                    });
                }
                AgentTurnEvent::Delta { text, replace, .. } => {
                    received_any_delta = true;
                    let chunk = if replace {
                        // Snapshot-style replace: feed only the newly appended suffix if monotonic
                        let prev = parser.raw_text();
                        text.strip_prefix(prev).unwrap_or(&text)
                    } else {
                        text.as_str()
                    };
                    if let Ok(parse_events) = parser.feed(chunk) {
                        for pev in parse_events {
                            let acts = presentation.consume(PresentationInput::Stream(pev));
                            self.dispatch_presentation_actions(
                                turn_id,
                                acts,
                                presentation,
                                tts_router,
                                token,
                            )
                            .await;
                        }
                    }
                }
                AgentTurnEvent::Final { text } => {
                    if !received_any_delta {
                        if let Some(full) = text {
                            if let Ok(parse_events) = parser.feed(&full) {
                                for pev in parse_events {
                                    let acts = presentation.consume(PresentationInput::Stream(pev));
                                    self.dispatch_presentation_actions(
                                        turn_id,
                                        acts,
                                        presentation,
                                        tts_router,
                                        token,
                                    )
                                    .await;
                                }
                            }
                        }
                    }
                    return Ok(());
                }
                AgentTurnEvent::Error {
                    category,
                    safe_message,
                    ..
                } => return Err((category, safe_message)),
                AgentTurnEvent::Cancelled => {
                    return Err((ErrorCategory::Cancelled, "Agent 已取消本轮回复。".to_string()));
                }
            }
        }
        Ok(())
    }

    async fn dispatch_presentation_actions(
        &self,
        turn_id: &str,
        actions: Vec<PresentationAction>,
        presentation: &mut TurnPresentation,
        tts_router: &Arc<TtsRouter>,
        token: &TurnToken,
    ) {
        let mut pending_audio: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
        let mut queue: VecDeque<PresentationAction> = actions.into();

        while let Some(action) = queue.pop_front() {
            if token.is_cancelled() {
                return;
            }
            match action {
                PresentationAction::BeginBubble { index } => {
                    self.emit(RuntimeEvent::BubbleBegin {
                        turn_id: turn_id.to_string(),
                        index,
                    });
                }
                PresentationAction::UpdateBubble { index, text } => {
                    self.emit(RuntimeEvent::BubbleUpdate {
                        turn_id: turn_id.to_string(),
                        index,
                        text,
                    });
                }
                PresentationAction::FinalizeBubble {
                    segment,
                    duration_ms,
                    has_audio,
                    ..
                } => {
                    self.companion_state
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .current_mood = segment.mood.clone();
                    self.emit(RuntimeEvent::MoodChanged {
                        mood: segment.mood.clone(),
                    });
                    self.emit(RuntimeEvent::BubbleFinalize {
                        turn_id: turn_id.to_string(),
                        segment,
                        duration_ms,
                        has_audio,
                    });
                }
                PresentationAction::SetMood { mood } => {
                    self.companion_state
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .current_mood = mood.clone();
                    self.emit(RuntimeEvent::MoodChanged { mood });
                }
                PresentationAction::SubmitTts { segment } => {
                    let idx = segment.index;
                    match tts_router.synthesize_segment(&segment).await {
                        Ok(Some(audio)) => {
                            let dur = audio.duration_ms;
                            pending_audio.insert(idx, audio.wav_bytes);
                            for next in presentation.tts_ready(idx, true, dur) {
                                queue.push_back(next);
                            }
                        }
                        Ok(None) | Err(_) => {
                            // TTS unavailable/failed -> immediately fall back to text-only bubble!
                            for next in presentation.tts_ready(idx, false, 0) {
                                queue.push_back(next);
                            }
                        }
                    }
                }
                PresentationAction::PlayAudio { index, duration_ms } => {
                    if let Some(wav_bytes) = pending_audio.remove(&index) {
                        self.play_wav_and_wait(wav_bytes, duration_ms, token).await;
                    }
                    for next in presentation.audio_finished(index) {
                        queue.push_back(next);
                    }
                }
                PresentationAction::ShowStatus { state, safe_text } => {
                    self.emit(RuntimeEvent::StatusUpdate { state, safe_text });
                }
                PresentationAction::CancelTts { .. } => {
                    if let Some(ref player) = *self.audio.lock().unwrap_or_else(|e| e.into_inner()) {
                        player.stop();
                    }
                }
                PresentationAction::RequestFormatRepair { .. }
                | PresentationAction::FinishTurn { .. }
                | PresentationAction::FailTurn { .. }
                | PresentationAction::CancelTurn { .. } => {}
            }
        }
    }

    async fn present_single_segment(
        &self,
        turn_id: &str,
        segment: ReplySegment,
        min_bubble_ms: u64,
        tts_router: &Arc<TtsRouter>,
        token: &TurnToken,
    ) {
        if token.is_cancelled() {
            return;
        }
        let synth = if tts_router.is_enabled() {
            tts_router.synthesize_segment(&segment).await.ok().flatten()
        } else {
            None
        };
        let (has_audio, duration_ms, wav_opt) = match synth {
            Some(audio) => (
                true,
                meapet_audio::bubble_duration_ms(audio.duration_ms, min_bubble_ms),
                Some((audio.wav_bytes, audio.duration_ms)),
            ),
            None => (false, min_bubble_ms, None),
        };
        self.companion_state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .current_mood = segment.mood.clone();
        self.emit(RuntimeEvent::MoodChanged {
            mood: segment.mood.clone(),
        });
        self.emit(RuntimeEvent::BubbleFinalize {
            turn_id: turn_id.to_string(),
            segment,
            duration_ms,
            has_audio,
        });
        if let Some((wav, audio_ms)) = wav_opt {
            self.play_wav_and_wait(wav, audio_ms, token).await;
        }
    }

    async fn play_wav_and_wait(&self, wav_bytes: Vec<u8>, duration_ms: u64, token: &TurnToken) {
        let player_opt = self
            .audio
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(player) = player_opt else {
            return;
        };
        if player.play_wav_bytes(wav_bytes).is_err() {
            return;
        }
        let cancel = token.cancellation_token();
        let max_wait = Duration::from_millis(duration_ms.saturating_add(1500));
        let deadline = tokio::time::Instant::now() + max_wait;
        while player.is_playing() && tokio::time::Instant::now() < deadline {
            tokio::select! {
                _ = cancel.cancelled() => {
                    player.stop();
                    return;
                }
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
    }

    /// Produces a unified, honest [`DoctorReport`] across all subsystems (`--doctor --doctor-format json`).
    pub fn run_doctor(&self) -> DoctorReport {
        let cfg = self.config_snapshot();
        let memory_diag = self.memory.diagnostics();
        let tts_diag = self
            .tts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .doctor_report();
        let audio_diag = probe_audio_output();

        let backend_label = if cfg.llm.mode == "agent" {
            cfg.llm.agent.kind.clone()
        } else {
            cfg.llm.direct.protocol.clone()
        };

        let backend = if cfg.llm.mode == "agent" {
            let agent = self
                .agent_client
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match agent {
                Some(client) => match client.state() {
                    AgentConnectionState::Online => BackendDoctorStatus::Ready {
                        mode: "agent".to_string(),
                        protocol_or_kind: cfg.llm.agent.kind.clone(),
                        endpoint: cfg.llm.agent.base_url.clone(),
                    },
                    AgentConnectionState::Fatal => BackendDoctorStatus::AgentFatal {
                        kind: cfg.llm.agent.kind.clone(),
                        reason: client
                            .fatal_reason()
                            .unwrap_or_else(|| "Agent Link 认证或握手失败".to_string()),
                    },
                    _ => BackendDoctorStatus::AgentConnecting {
                        kind: cfg.llm.agent.kind.clone(),
                        endpoint: cfg.llm.agent.base_url.clone(),
                    },
                },
                None => BackendDoctorStatus::InvalidConfig {
                    reason: format!("不支持或未启动的 Agent 类型: {}", cfg.llm.agent.kind),
                },
            }
        } else {
            match DirectProtocol::parse(&cfg.llm.direct.protocol) {
                Ok(proto) => match meapet_direct::validate_base_url(&cfg.llm.direct.api_base) {
                    Ok(url) => {
                        let key = cfg.llm.direct.resolved_api_key();
                        if proto != DirectProtocol::OllamaChat && key.is_empty() {
                            BackendDoctorStatus::MissingApiKey {
                                mode: "direct".to_string(),
                                protocol: proto.as_str().to_string(),
                                endpoint: url,
                            }
                        } else {
                            BackendDoctorStatus::Ready {
                                mode: "direct".to_string(),
                                protocol_or_kind: proto.as_str().to_string(),
                                endpoint: url,
                            }
                        }
                    }
                    Err(err) => BackendDoctorStatus::InvalidConfig {
                        reason: err.safe_message,
                    },
                },
                Err(err) => BackendDoctorStatus::InvalidConfig {
                    reason: err.safe_message,
                },
            }
        };

        let is_agent_link =
            cfg.llm.mode == "agent" && cfg.llm.agent.kind.eq_ignore_ascii_case("agent_link");
        let companion_mcp = if !cfg.agent_control.enabled {
            McpDoctorStatus::Disabled
        } else if is_agent_link {
            McpDoctorStatus::SkippedForAgentLink
        } else if let Some(ref srv) = *self.mcp_server.lock().unwrap_or_else(|e| e.into_inner()) {
            McpDoctorStatus::Running {
                endpoint: srv.endpoint_url(),
            }
        } else {
            McpDoctorStatus::Failed {
                reason: self
                    .mcp_last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .unwrap_or_else(|| "Companion MCP 未启动".to_string()),
            }
        };

        let overall_ready = memory_diag.schema_version == meapet_memory::SCHEMA_VERSION
            && matches!(backend, BackendDoctorStatus::Ready { .. });

        DoctorReport {
            doctor_schema_version: 1,
            overall_ready,
            config: ConfigDoctorReport {
                path: self
                    .config_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(in-memory)".to_string()),
                schema_version: cfg.schema_version,
                migrated_backup: self
                    .migrated_config_backup
                    .as_ref()
                    .map(|p| p.display().to_string()),
                mode: cfg.llm.mode,
                backend_label,
            },
            memory: memory_diag,
            backend,
            companion_mcp,
            tts: tts_diag,
            audio: audio_diag,
            capabilities: self.capabilities_snapshot(),
        }
    }

    /// Handles a local IPC `PanelToPet` command synchronously from the IPC worker thread,
    /// bridging async operations cleanly via the provided Tokio handle.
    pub fn handle_ipc_request(
        self: &Arc<Self>,
        req: PanelToPet,
        rt_handle: &tokio::runtime::Handle,
        snapshot_provider: impl FnOnce() -> PetSnapshot,
    ) -> PetToPanel {
        let id = req.id;
        match req.command {
            PanelCommand::Ping => make_pong(&req),
            PanelCommand::GetState => PetToPanel::StateSnapshot {
                id,
                state: snapshot_provider(),
            },
            PanelCommand::SubmitChat {
                text,
                motion_group,
                motion_index,
            } => {
                if let Some(group) = motion_group.filter(|g| !g.trim().is_empty()) {
                    self.emit(RuntimeEvent::MotionRequested {
                        group,
                        index: motion_index.unwrap_or(0),
                    });
                }
                let _enter = rt_handle.enter();
                match self.submit_chat(text, "panel") {
                    Ok(turn_id) => PetToPanel::CommandAck {
                        id,
                        ok: true,
                        detail: format!("turn_started:{turn_id}"),
                        state: snapshot_provider(),
                    },
                    Err(err) => PetToPanel::CommandAck {
                        id,
                        ok: false,
                        detail: err,
                        state: snapshot_provider(),
                    },
                }
            }
            PanelCommand::CancelTurn => {
                let rt = Arc::clone(self);
                rt_handle.block_on(async move { rt.cancel_current_turn().await });
                PetToPanel::CommandAck {
                    id,
                    ok: true,
                    detail: "turn_cancelled".to_string(),
                    state: snapshot_provider(),
                }
            }
            PanelCommand::SetVolume { tts_volume_percent } => {
                self.set_tts_volume_percent(tts_volume_percent);
                PetToPanel::CommandAck {
                    id,
                    ok: true,
                    detail: format!("tts_volume_percent={}", tts_volume_percent.min(100)),
                    state: snapshot_provider(),
                }
            }
            PanelCommand::GetConfig => {
                let redacted = self.config_snapshot().redacted();
                PetToPanel::JsonResponse {
                    id,
                    ok: true,
                    detail: "ok".to_string(),
                    payload: serde_json::to_value(redacted).unwrap_or_else(|_| json!({})),
                }
            }
            PanelCommand::SaveConfig { config_json } => {
                match serde_json::from_str::<ConfigV2>(&config_json) {
                    Ok(mut incoming) => {
                        // If a secret field came back masked as "***", preserve the existing value!
                        let existing = self.config_snapshot();
                        if incoming.llm.direct.api_key == "***" {
                            incoming.llm.direct.api_key = existing.llm.direct.api_key;
                        }
                        if incoming.llm.agent.auth_token == "***" {
                            incoming.llm.agent.auth_token = existing.llm.agent.auth_token;
                        }
                        if incoming.agent_control.auth_token == "***" {
                            incoming.agent_control.auth_token = existing.agent_control.auth_token;
                        }
                        if incoming.tts.api_key == "***" {
                            incoming.tts.api_key = existing.tts.api_key;
                        }
                        let rt = Arc::clone(self);
                        match rt_handle.block_on(async move { rt.reload_config(incoming).await }) {
                            Ok(()) => PetToPanel::JsonResponse {
                                id,
                                ok: true,
                                detail: "配置已保存并热重载。".to_string(),
                                payload: serde_json::to_value(self.config_snapshot().redacted())
                                    .unwrap_or_else(|_| json!({})),
                            },
                            Err(err) => PetToPanel::JsonResponse {
                                id,
                                ok: false,
                                detail: err,
                                payload: json!({}),
                            },
                        }
                    }
                    Err(e) => PetToPanel::JsonResponse {
                        id,
                        ok: false,
                        detail: format!("配置 JSON 格式错误: {e}"),
                        payload: json!({}),
                    },
                }
            }
            PanelCommand::GetTimeline { limit } => {
                let key = self.current_conversation_key();
                let max = limit.unwrap_or(20).clamp(1, 100);
                match self.memory.load_conversation_turns(Some(&key), max) {
                    Ok(turns) => PetToPanel::JsonResponse {
                        id,
                        ok: true,
                        detail: "ok".to_string(),
                        payload: json!({
                            "conversation_key": key,
                            "affection": self.memory.get_affection(),
                            "affection_tier": self.memory.get_affection_tier().label,
                            "turns": turns,
                        }),
                    },
                    Err(err) => PetToPanel::JsonResponse {
                        id,
                        ok: false,
                        detail: err,
                        payload: json!({}),
                    },
                }
            }
            PanelCommand::ListMemories {
                page,
                page_size,
                query,
                memory_type,
            } => {
                let page_size = page_size.clamp(1, 50);
                let result = if let Some(q) = query.filter(|s| !s.trim().is_empty()) {
                    self.memory
                        .search_memories(&q, page_size, memory_type.as_deref())
                        .map(|items| {
                            let len = items.len();
                            (items, len)
                        })
                } else {
                    self.memory
                        .list_memories(page.max(1), page_size, memory_type.as_deref())
                };
                match result {
                    Ok((items, total)) => PetToPanel::JsonResponse {
                        id,
                        ok: true,
                        detail: "ok".to_string(),
                        payload: json!({
                            "items": items,
                            "total": total,
                            "affection": self.memory.get_affection(),
                            "affection_tier": self.memory.get_affection_tier().label,
                        }),
                    },
                    Err(err) => PetToPanel::JsonResponse {
                        id,
                        ok: false,
                        detail: err,
                        payload: json!({}),
                    },
                }
            }
            PanelCommand::CreateMemory {
                content,
                importance,
                memory_type,
                tags,
            } => match self.memory.create_memory(
                &content,
                importance,
                &memory_type,
                &tags,
                &json!({"source": "panel"}),
                &[],
                1.0,
            ) {
                Ok(mid) => PetToPanel::JsonResponse {
                    id,
                    ok: true,
                    detail: format!("已创建记忆 #{mid}"),
                    payload: json!({"id": mid}),
                },
                Err(err) => PetToPanel::JsonResponse {
                    id,
                    ok: false,
                    detail: err,
                    payload: json!({}),
                },
            },
            PanelCommand::UpdateMemory {
                id: mem_id,
                content,
                importance,
                memory_type,
                tags,
            } => match self.memory.update_memory(
                mem_id,
                content.as_deref(),
                importance,
                memory_type.as_deref(),
                tags.as_deref(),
            ) {
                Ok(updated) => PetToPanel::JsonResponse {
                    id,
                    ok: updated,
                    detail: if updated {
                        format!("已更新记忆 #{mem_id}")
                    } else {
                        format!("未找到记忆 #{mem_id}")
                    },
                    payload: json!({"updated": updated}),
                },
                Err(err) => PetToPanel::JsonResponse {
                    id,
                    ok: false,
                    detail: err,
                    payload: json!({}),
                },
            },
            PanelCommand::DeleteMemory { id: mem_id } => match self.memory.delete_memory(mem_id) {
                Ok(deleted) => PetToPanel::JsonResponse {
                    id,
                    ok: deleted,
                    detail: if deleted {
                        format!("已删除记忆 #{mem_id}")
                    } else {
                        format!("未找到记忆 #{mem_id}")
                    },
                    payload: json!({"deleted": deleted}),
                },
                Err(err) => PetToPanel::JsonResponse {
                    id,
                    ok: false,
                    detail: err,
                    payload: json!({}),
                },
            },
            PanelCommand::ClearMemory => {
                let mut cfg = self.config_snapshot();
                if cfg.llm.mode == "agent" {
                    // Per docs/backend-and-control.md §9: Agent mode creates a new session_id
                    // and leaves old timelines read-only; never claims to delete Agent internal memory!
                    cfg.llm.agent.session_id = format!("meapet-sess-{}", generate_hex_id(12));
                    let new_sid = cfg.llm.agent.session_id.clone();
                    let rt = Arc::clone(self);
                    let res = rt_handle.block_on(async move { rt.reload_config(cfg).await });
                    match res {
                        Ok(()) => PetToPanel::JsonResponse {
                            id,
                            ok: true,
                            detail: format!("已为 Agent 模式创建新会话 {new_sid}（旧时间线只读保留）。"),
                            payload: json!({"mode": "agent", "new_session_id": new_sid}),
                        },
                        Err(err) => PetToPanel::JsonResponse {
                            id,
                            ok: false,
                            detail: err,
                            payload: json!({}),
                        },
                    }
                } else {
                    match self.memory.reset_all() {
                        Ok(()) => PetToPanel::JsonResponse {
                            id,
                            ok: true,
                            detail: "已清空直连模式本地记忆、对话历史与时间线。".to_string(),
                            payload: json!({"mode": "direct", "cleared": true}),
                        },
                        Err(err) => PetToPanel::JsonResponse {
                            id,
                            ok: false,
                            detail: err,
                            payload: json!({}),
                        },
                    }
                }
            }
            PanelCommand::RunDoctor => {
                let report = self.run_doctor();
                PetToPanel::JsonResponse {
                    id,
                    ok: true,
                    detail: "ok".to_string(),
                    payload: serde_json::to_value(report).unwrap_or_else(|_| json!({})),
                }
            }
            PanelCommand::TriggerMotion { group, index } => {
                self.emit(RuntimeEvent::MotionRequested {
                    group: group.clone(),
                    index,
                });
                PetToPanel::CommandAck {
                    id,
                    ok: true,
                    detail: format!("motion {group}:{index} queued"),
                    state: snapshot_provider(),
                }
            }
            PanelCommand::SetExpression { name } => {
                self.companion_state
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .current_mood = name.clone();
                self.emit(RuntimeEvent::MoodChanged { mood: name.clone() });
                PetToPanel::CommandAck {
                    id,
                    ok: true,
                    detail: format!("expression '{name}' applied"),
                    state: snapshot_provider(),
                }
            }
            PanelCommand::SetStandbyClickThrough { enabled } => PetToPanel::CommandAck {
                id,
                ok: true,
                detail: format!("standby_click_through={enabled}"),
                state: snapshot_provider(),
            },
            PanelCommand::Shutdown => PetToPanel::CommandAck {
                id,
                ok: true,
                detail: "shutdown".to_string(),
                state: snapshot_provider(),
            },
        }
    }

    /// Gracefully stops active turns, audio, TTS subprocess workers, Agent Link, and MCP server.
    pub async fn shutdown(&self) {
        self.cancel_current_turn().await;
        self.tts.read().unwrap_or_else(|e| e.into_inner()).stop_workers();
        if let Some(agent) = self
            .agent_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            agent.shutdown();
        }
        if let Some(mcp) = self
            .mcp_server
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            mcp.shutdown();
        }
    }
}

fn build_tts_router(cfg: &ConfigV2) -> TtsRouter {
    let mut ref_audios = BTreeMap::new();
    for (lang, r) in &cfg.tts.reference_audios {
        if !r.path.trim().is_empty() {
            ref_audios.insert(lang.clone(), r.path.clone());
        }
    }
    let mimo = MimoTtsConfig {
        api_key: cfg.tts.resolved_api_key(),
        api_base: cfg.tts.api_base.clone(),
        model: cfg.tts.model.clone(),
        voice: cfg.tts.voice.clone(),
        style: cfg.tts.style.clone(),
        voice_clone: cfg.tts.voice_clone,
        clone_ref: cfg.tts.clone_ref.clone(),
        reference_audios: ref_audios,
        timeout_seconds: 60,
    };

    TtsRouter::new(TtsRouterConfig {
        enabled: cfg.tts.enabled,
        engine: TtsEngineKind::parse(&cfg.tts.engine),
        voice_lang: cfg.tts.voice_lang.clone(),
        sherpa_library_path: non_empty_path(&cfg.tts.sherpa_library_path),
        sherpa_model_dir: non_empty_path(&cfg.tts.onnx_model_dir),
        sherpa_speaker_id: cfg.tts.onnx_speaker,
        sherpa_speed: cfg.tts.onnx_speed,
        sherpa_num_threads: cfg.tts.onnx_num_threads,
        vits_python: non_empty_path(&cfg.tts.vits_python),
        vits_script: non_empty_path(&cfg.tts.vits_script),
        vits_model: non_empty_path(&cfg.tts.vits_model),
        vits_config: non_empty_path(&cfg.tts.vits_config),
        vits_speaker: cfg.tts.vits_speaker.clone(),
        mimo,
    })
}

/// Convenience helper for CLI `--doctor --doctor-format json` without starting UI.
pub async fn run_cli_doctor(
    config_path: Option<&Path>,
    memory_db_path: Option<&Path>,
) -> Result<DoctorReport, String> {
    let opts = RuntimeOptions {
        config_path: config_path.map(Path::to_path_buf),
        memory_db_path: memory_db_path.map(Path::to_path_buf),
        enable_audio_output: false,
        ..RuntimeOptions::headless_in_memory()
    };
    let rt = AppRuntime::start(opts).await?;
    let report = rt.run_doctor();
    rt.shutdown().await;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::Router;
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn direct_llm_end_to_end_streaming_bubble_memory_affection_and_doctor() {
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"绝密推理内容不应出现\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"<MEAPET_SEGMENT><DISPLAY>你好呀，主人！</DISPLAY>\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"<META>{\\\"voice_text\\\":\\\"你好呀，主人！\\\",\\\"voice_language\\\":\\\"zh-CN\\\",\\\"mood\\\":\\\"happy\\\",\\\"tts_style\\\":\\\"轻快\\\"}</META></MEAPET_SEGMENT><MEAPET_DONE />\"}}]}\n\n",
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

        let rt = AppRuntime::start(RuntimeOptions::headless_in_memory())
            .await
            .unwrap();
        let mut cfg = rt.config_snapshot();
        cfg.llm.mode = "direct".to_string();
        cfg.llm.direct.protocol = "openai_chat".to_string();
        cfg.llm.direct.api_base = format!("http://{addr}/v1");
        cfg.llm.direct.api_key = "test-key".to_string();
        cfg.tts.enabled = false;
        rt.reload_config(cfg).await.unwrap();

        let doctor = rt.run_doctor();
        assert!(doctor.overall_ready);
        assert_eq!(doctor.memory.schema_version, 6);

        let mut events = rt.subscribe();
        let turn_id = rt.submit_chat("早安，梅尔！", "test").unwrap();

        let mut finalized_text = String::new();
        let mut saw_finished = false;
        let mut saw_affection = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            {
                match ev {
                    RuntimeEvent::BubbleFinalize { segment, .. } => {
                        assert!(!segment.display_text.contains("绝密推理"));
                        finalized_text = segment.display_text;
                        assert_eq!(segment.mood, "happy");
                    }
                    RuntimeEvent::AffectionChanged { affection, .. } => {
                        assert_eq!(affection, 6);
                        saw_affection = true;
                    }
                    RuntimeEvent::TurnFinished { turn_id: tid, .. } if tid == turn_id => {
                        saw_finished = true;
                        break;
                    }
                    _ => {}
                }
            }
        }

        assert!(saw_finished);
        assert!(saw_affection);
        assert_eq!(finalized_text, "你好呀，主人！");

        // Verify persisted conversation_turns timeline
        let turns = rt
            .memory()
            .load_conversation_turns(Some(&rt.current_conversation_key()), 10)
            .unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status, TurnStatus::Complete);
        assert_eq!(turns[0].segments[0].display_text, "你好呀，主人！");

        rt.shutdown().await;
    }

    #[tokio::test]
    async fn tts_failure_falls_back_to_text_bubble_immediately_without_blocking() {
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"<MEAPET_SEGMENT><DISPLAY>语音失败也要展示气泡！</DISPLAY><META>{\\\"voice_text\\\":\\\"语音失败也要展示气泡！\\\",\\\"voice_language\\\":\\\"zh-CN\\\",\\\"mood\\\":\\\"curious\\\",\\\"tts_style\\\":\\\"\\\"}</META></MEAPET_SEGMENT><MEAPET_DONE />\"}}]}\n\n",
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

        let rt = AppRuntime::start(RuntimeOptions::headless_in_memory())
            .await
            .unwrap();
        let mut cfg = rt.config_snapshot();
        cfg.llm.direct.api_base = format!("http://{addr}/v1");
        cfg.llm.direct.api_key = "k".to_string();
        // Enable MiMo TTS with NO API key -> guaranteed failure -> must fall back to text bubble!
        cfg.tts.enabled = true;
        cfg.tts.engine = "mimo".to_string();
        cfg.tts.api_key = String::new();
        rt.reload_config(cfg).await.unwrap();

        let mut events = rt.subscribe();
        let turn_id = rt.submit_chat("测试语音回退", "test").unwrap();

        let mut got_fallback_bubble = false;
        let mut saw_finished = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            {
                match ev {
                    RuntimeEvent::BubbleFinalize {
                        segment,
                        has_audio,
                        duration_ms,
                        ..
                    } => {
                        assert!(!has_audio);
                        assert_eq!(duration_ms, 8000);
                        assert_eq!(segment.display_text, "语音失败也要展示气泡！");
                        got_fallback_bubble = true;
                    }
                    RuntimeEvent::TurnFinished { turn_id: tid, .. } if tid == turn_id => {
                        saw_finished = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(got_fallback_bubble);
        assert!(saw_finished);
        rt.shutdown().await;
    }

    #[tokio::test]
    async fn agent_link_v1_end_to_end_through_app_runtime_with_tools_and_isolated_timeline() {
        use futures_util::{SinkExt, StreamExt};
        use meapet_agent::AgentEnvelope;
        use tokio_tungstenite::accept_async;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();

            let hello: AgentEnvelope =
                serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            assert_eq!(hello.msg_type, "control.hello");

            let ready = AgentEnvelope::new(
                "control.ready",
                "r-1",
                &hello.session_id,
                &hello.id,
                json!({
                    "version": "1.0",
                    "authenticated": true,
                    "agent_name": "E2EAgent",
                    "server_version": "1.0",
                    "capabilities": {
                        "chat": {"submit": true, "streaming": true, "cancel": true},
                        "tools": {"dynamic": true, "call": true, "cancel": true}
                    },
                    "required_extensions": []
                })
                .as_object()
                .unwrap()
                .clone(),
                serde_json::Map::new(),
            );
            ws.send(Message::Text(serde_json::to_string(&ready).unwrap()))
                .await
                .unwrap();

            // Receive tools.snapshot
            let snap: AgentEnvelope =
                serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap())
                    .unwrap();
            assert_eq!(snap.msg_type, "tools.snapshot");

            // Call meapet_get_state and verify ZERO secret leakage
            let get_state_call = AgentEnvelope::new(
                "tool.call",
                "call-state-1",
                &hello.session_id,
                "",
                json!({"name": "meapet_get_state", "arguments": {}})
                    .as_object()
                    .unwrap()
                    .clone(),
                serde_json::Map::new(),
            );
            ws.send(Message::Text(
                serde_json::to_string(&get_state_call).unwrap(),
            ))
            .await
            .unwrap();

            let mut deferred_submit = None;
            let mut saw_state_result = false;
            while !saw_state_result {
                let frame: AgentEnvelope =
                    serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap())
                        .unwrap();
                match frame.msg_type.as_str() {
                    "chat.submit" => deferred_submit = Some(frame),
                    "tool.result" if frame.reply_to == "call-state-1" => {
                        let text = serde_json::to_string(&frame.payload).unwrap();
                        assert!(!text.contains("super-secret-agent-token"));
                        assert!(frame.payload["result"]["frontend_capabilities"].is_object());
                        assert!(frame.payload["result"]["companion_state"].is_object());
                        saw_state_result = true;
                    }
                    _ => {}
                }
            }

            let submit = match deferred_submit {
                Some(s) => s,
                None => loop {
                    let frame: AgentEnvelope = serde_json::from_str(
                        &ws.next().await.unwrap().unwrap().into_text().unwrap(),
                    )
                    .unwrap();
                    if frame.msg_type == "chat.submit" {
                        break frame;
                    }
                },
            };

            let delta = AgentEnvelope::new(
                "chat.delta",
                "d-1",
                &hello.session_id,
                &submit.id,
                json!({
                    "seq": 1,
                    "text": "<MEAPET_SEGMENT><DISPLAY>来自 Agent Link 的回复！</DISPLAY><META>{\"voice_text\":\"来自 Agent Link 的回复！\",\"voice_language\":\"zh-CN\",\"mood\":\"happy\",\"tts_style\":\"\"}</META></MEAPET_SEGMENT><MEAPET_DONE />",
                    "replace": false
                })
                .as_object()
                .unwrap()
                .clone(),
                serde_json::Map::new(),
            );
            let fin = AgentEnvelope::new(
                "chat.final",
                "f-1",
                &hello.session_id,
                &submit.id,
                serde_json::Map::new(),
                serde_json::Map::new(),
            );
            ws.send(Message::Text(serde_json::to_string(&delta).unwrap()))
                .await
                .unwrap();
            ws.send(Message::Text(serde_json::to_string(&fin).unwrap()))
                .await
                .unwrap();
        });

        let rt = AppRuntime::start(RuntimeOptions::headless_in_memory())
            .await
            .unwrap();
        let mut cfg = rt.config_snapshot();
        cfg.llm.mode = "agent".to_string();
        cfg.llm.agent.kind = "agent_link".to_string();
        cfg.llm.agent.base_url = format!("ws://{addr}/agent-link");
        cfg.llm.agent.auth_token = "super-secret-agent-token".to_string();
        // Even if agent_control.enabled=true, Companion MCP must be skipped in Agent Link mode!
        cfg.agent_control.enabled = true;
        rt.reload_config(cfg).await.unwrap();

        let doc = rt.run_doctor();
        assert_eq!(doc.companion_mcp, McpDoctorStatus::SkippedForAgentLink);

        let mut events = rt.subscribe();
        let turn_id = rt.submit_chat("你好 Agent", "test").unwrap();

        let mut got_reply = String::new();
        let mut finished = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            {
                match ev {
                    RuntimeEvent::BubbleFinalize { segment, .. } => got_reply = segment.display_text,
                    RuntimeEvent::TurnFinished { turn_id: tid, mode } if tid == turn_id => {
                        assert_eq!(mode, "agent");
                        finished = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        server_task.await.unwrap();
        assert!(finished);
        assert_eq!(got_reply, "来自 Agent Link 的回复！");
        // Agent mode must NOT mutate Direct mode chat_history!
        assert!(rt.memory().get_recent_chats(10, false).unwrap().is_empty());

        rt.shutdown().await;
    }

    #[tokio::test]
    async fn companion_mcp_capability_validation_and_redaction_through_app_runtime() {
        let rt = AppRuntime::start(RuntimeOptions::headless_in_memory())
            .await
            .unwrap();
        let mut cfg = rt.config_snapshot();
        cfg.llm.mode = "direct".to_string();
        cfg.llm.direct.api_key = "sk-top-secret-must-never-leak".to_string();
        cfg.agent_control.enabled = true;
        cfg.agent_control.listen_host = "127.0.0.1".to_string();
        cfg.agent_control.port = 0; // ephemeral port
        cfg.agent_control.allowed_agent_ip = "127.0.0.1".to_string();
        cfg.agent_control.auth_token = "companion-mcp-test-token-with-more-than-32-chars".to_string();
        rt.reload_config(cfg).await.unwrap();

        let doc = rt.run_doctor();
        assert!(matches!(doc.companion_mcp, McpDoctorStatus::Running { .. }));

        // Verify meapet_express returns "unsupported" for unknown mood and "applied" for valid mood
        let bad_mood = rt
            .registry()
            .invoke("meapet_express", "req-1", json!({"mood": "alien_rage"}))
            .unwrap();
        assert_eq!(bad_mood["status"], "unsupported");

        let ok_mood = rt
            .registry()
            .invoke("meapet_express", "req-2", json!({"mood": "happy"}))
            .unwrap();
        assert_eq!(ok_mood["status"], "applied");

        // Verify meapet_get_state never leaks API keys or tokens
        let st = rt
            .registry()
            .invoke("meapet_get_state", "req-3", json!({}))
            .unwrap();
        let st_str = serde_json::to_string(&st).unwrap();
        assert!(!st_str.contains("sk-top-secret"));
        assert!(!st_str.contains("companion-mcp-test-token"));
        assert_eq!(st["companion_state"]["current_mood"], "happy");

        rt.shutdown().await;
    }
}
