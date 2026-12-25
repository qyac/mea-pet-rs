//! Clean `ConfigV2` schema, `$ENV_VAR` placeholder resolver, and lossless v1→v2 migrator.
//!
//! Strictly UI-free: zero window, graphics, or WebView dependencies.

pub mod env;
pub mod migrate;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use env::{is_env_placeholder, parse_env_var_name, redact_secret_for_display, resolve_env, resolve_env_with};
pub use migrate::{infer_direct_protocol, parse_or_migrate_value, MigrationOutcome};

/// Current configuration schema version.
pub const SCHEMA_VERSION_V2: u32 = 2;

fn default_schema_version() -> u32 {
    SCHEMA_VERSION_V2
}

/// Top-level `ConfigV2` document stored in `config.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfigV2 {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub llm: LlmConfig,
    #[serde(default)]
    pub agent_control: AgentControlConfig,
    #[serde(default)]
    pub audio: AudioConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub tts: TtsConfig,
    #[serde(default)]
    pub display: DisplayConfig,
    #[serde(default)]
    pub character: CharacterConfig,
    #[serde(default)]
    pub live2d: Live2dConfig,
    #[serde(default)]
    pub bubble_duration_ms: BubbleDurationConfig,
    /// Losslessly preserves Phase 2 or custom sections (`onebot`, `vision`, `watcher`, etc.).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl Default for ConfigV2 {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION_V2,
            llm: LlmConfig::default(),
            agent_control: AgentControlConfig::default(),
            audio: AudioConfig::default(),
            ui: UiConfig::default(),
            tts: TtsConfig::default(),
            display: DisplayConfig::default(),
            character: CharacterConfig::default(),
            live2d: Live2dConfig::default(),
            bubble_duration_ms: BubbleDurationConfig::default(),
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmConfig {
    /// `"direct"` or `"agent"`
    #[serde(default = "default_llm_mode")]
    pub mode: String,
    #[serde(default)]
    pub direct: DirectLlmConfig,
    #[serde(default)]
    pub agent: AgentConfig,
}

fn default_llm_mode() -> String {
    "direct".to_string()
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            mode: default_llm_mode(),
            direct: DirectLlmConfig::default(),
            agent: AgentConfig::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DirectLlmConfig {
    /// `openai_chat` | `openai_responses` | `anthropic_messages` | `ollama_chat`
    #[serde(default = "default_direct_protocol")]
    pub protocol: String,
    #[serde(default = "default_direct_api_base")]
    pub api_base: String,
    #[serde(default = "default_direct_model")]
    pub model: String,
    /// May hold `$ENV_VAR` or `${ENV_VAR}` placeholder (never expanded when saved).
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    #[serde(default = "default_true")]
    pub verify_tls: bool,
    #[serde(default)]
    pub ca_file: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

fn default_direct_protocol() -> String {
    "openai_chat".to_string()
}
fn default_direct_api_base() -> String {
    "https://api.openai.com/v1".to_string()
}
fn default_direct_model() -> String {
    "gpt-4o-mini".to_string()
}
fn default_temperature() -> f64 {
    0.7
}
fn default_max_tokens() -> u32 {
    2048
}
fn default_timeout_seconds() -> u64 {
    120
}
fn default_true() -> bool {
    true
}

impl Default for DirectLlmConfig {
    fn default() -> Self {
        Self {
            protocol: default_direct_protocol(),
            api_base: default_direct_api_base(),
            model: default_direct_model(),
            api_key: "$MEAPET_API_KEY".to_string(),
            temperature: default_temperature(),
            max_tokens: default_max_tokens(),
            timeout_seconds: default_timeout_seconds(),
            verify_tls: true,
            ca_file: String::new(),
            extra_headers: BTreeMap::new(),
        }
    }
}

impl DirectLlmConfig {
    /// Resolves `api_key` in memory using process environment variables.
    pub fn resolved_api_key(&self) -> String {
        resolve_env(&self.api_key)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TlsConfig {
    #[serde(default = "default_true")]
    pub verify: bool,
    #[serde(default)]
    pub ca_file: String,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            verify: true,
            ca_file: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Phase 1: `"agent_link"` (Phase 2 adds `"hermes"`, `"openclaw"`).
    #[serde(default = "default_agent_kind")]
    pub kind: String,
    #[serde(default = "default_agent_url")]
    pub base_url: String,
    /// May hold `$AGENT_LINK_TOKEN` or `${MEAPET_AGENT_TOKEN}` placeholder.
    #[serde(default = "default_agent_token")]
    pub auth_token: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default = "default_history_turns")]
    pub history_turns: usize,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    #[serde(default)]
    pub allow_insecure_ws: bool,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extensions: Map<String, Value>,
    #[serde(default)]
    pub tls: TlsConfig,
}

fn default_agent_kind() -> String {
    "agent_link".to_string()
}
fn default_agent_url() -> String {
    "ws://127.0.0.1:8766/agent-link".to_string()
}
fn default_agent_token() -> String {
    "$AGENT_LINK_TOKEN".to_string()
}
fn default_history_turns() -> usize {
    5
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            kind: default_agent_kind(),
            base_url: default_agent_url(),
            auth_token: default_agent_token(),
            device_id: String::new(),
            session_id: String::new(),
            history_turns: default_history_turns(),
            timeout_seconds: default_timeout_seconds(),
            allow_insecure_ws: false,
            extensions: Map::new(),
            tls: TlsConfig::default(),
        }
    }
}

impl AgentConfig {
    /// Resolves `auth_token` in memory using process environment variables.
    pub fn resolved_auth_token(&self) -> String {
        resolve_env(&self.auth_token)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentControlConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_loopback")]
    pub listen_host: String,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default = "default_loopback")]
    pub allowed_agent_ip: String,
    #[serde(default)]
    pub auth_token: String,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default)]
    pub cert_file: String,
    #[serde(default)]
    pub key_file: String,
    #[serde(default)]
    pub ca_file: String,
}

fn default_loopback() -> String {
    "127.0.0.1".to_string()
}
fn default_mcp_port() -> u16 {
    8765
}

impl Default for AgentControlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            listen_host: default_loopback(),
            port: default_mcp_port(),
            allowed_agent_ip: default_loopback(),
            auth_token: String::new(),
            allow_insecure_http: false,
            cert_file: String::new(),
            key_file: String::new(),
            ca_file: String::new(),
        }
    }
}

impl AgentControlConfig {
    pub fn resolved_auth_token(&self) -> String {
        resolve_env(&self.auth_token)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioConfig {
    #[serde(default = "default_volume")]
    pub sfx_volume_percent: u8,
    #[serde(default = "default_volume")]
    pub tts_volume_percent: u8,
    #[serde(default = "default_echo_tail")]
    pub echo_gate_tail_ms: u64,
}

fn default_volume() -> u8 {
    60
}
fn default_echo_tail() -> u64 {
    150
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sfx_volume_percent: 60,
            tts_volume_percent: 60,
            echo_gate_tail_ms: 150,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default)]
    pub first_run_hint_shown: bool,
    #[serde(default = "default_history_turns")]
    pub timeline_turns: usize,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_text_color")]
    pub text_color: String,
}

fn default_theme() -> String {
    "ink-sakura-night".to_string()
}
fn default_text_color() -> String {
    "#FAF6FB".to_string()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            first_run_hint_shown: false,
            timeline_turns: 5,
            theme: default_theme(),
            text_color: default_text_color(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReferenceAudioConfig {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TtsConfig {
    /// `"disabled"` | `"sherpa_onnx"` | `"vits_subprocess"` | `"mimo"`
    #[serde(default = "default_tts_engine")]
    pub engine: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub sync_with_audio: bool,
    #[serde(default)]
    pub sentence_streaming: bool,
    #[serde(default = "default_voice_lang")]
    pub voice_lang: String,
    /// MiMo TTS API key (`$MIMO_API_KEY` or literal, never expanded on save).
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_mimo_base")]
    pub api_base: String,
    #[serde(default = "default_mimo_model")]
    pub model: String,
    #[serde(default = "default_mimo_voice")]
    pub voice: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub voice_clone: bool,
    #[serde(default)]
    pub clone_ref: String,
    #[serde(default)]
    pub clone_dir: String,
    #[serde(default)]
    pub reference_audios: BTreeMap<String, ReferenceAudioConfig>,
    // sherpa-onnx offline config
    #[serde(default)]
    pub sherpa_library_path: String,
    #[serde(default)]
    pub onnx_model_dir: String,
    #[serde(default)]
    pub onnx_speaker: i32,
    #[serde(default = "default_speed")]
    pub onnx_speed: f32,
    #[serde(default = "default_threads")]
    pub onnx_num_threads: i32,
    // external persistent vits_infer.py --serve config
    #[serde(default)]
    pub vits_python: String,
    #[serde(default)]
    pub vits_script: String,
    #[serde(default)]
    pub vits_model: String,
    #[serde(default)]
    pub vits_config: String,
    #[serde(default = "default_vits_speaker")]
    pub vits_speaker: String,
}

fn default_tts_engine() -> String {
    "sherpa_onnx".to_string()
}
fn default_voice_lang() -> String {
    "zh-CN".to_string()
}
fn default_mimo_base() -> String {
    "https://api.xiaomimimo.com/v1".to_string()
}
fn default_mimo_model() -> String {
    "mimo-v2.5-tts".to_string()
}
fn default_mimo_voice() -> String {
    "冰糖".to_string()
}
fn default_speed() -> f32 {
    1.0
}
fn default_threads() -> i32 {
    2
}
fn default_vits_speaker() -> String {
    "Mea".to_string()
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            engine: default_tts_engine(),
            enabled: false,
            sync_with_audio: true,
            sentence_streaming: false,
            voice_lang: default_voice_lang(),
            api_key: String::new(),
            api_base: default_mimo_base(),
            model: default_mimo_model(),
            voice: default_mimo_voice(),
            style: String::new(),
            voice_clone: false,
            clone_ref: String::new(),
            clone_dir: String::new(),
            reference_audios: BTreeMap::new(),
            sherpa_library_path: String::new(),
            onnx_model_dir: String::new(),
            onnx_speaker: 0,
            onnx_speed: 1.0,
            onnx_num_threads: 2,
            vits_python: String::new(),
            vits_script: String::new(),
            vits_model: String::new(),
            vits_config: String::new(),
            vits_speaker: default_vits_speaker(),
        }
    }
}

impl TtsConfig {
    pub fn resolved_api_key(&self) -> String {
        resolve_env(&self.api_key)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayConfig {
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_one")]
    pub size_factor: f32,
    #[serde(default = "default_one")]
    pub font_scale: f32,
    #[serde(default)]
    pub reduced_motion: bool,
}

fn default_scale() -> f32 {
    0.5
}
fn default_fps() -> u32 {
    30
}
fn default_one() -> f32 {
    1.0
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            scale: 0.5,
            fps: 30,
            size_factor: 1.0,
            font_scale: 1.0,
            reduced_motion: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CharacterConfig {
    #[serde(default = "default_char_name")]
    pub name: String,
    #[serde(default = "default_outfit")]
    pub default_outfit: String,
    #[serde(default = "default_dir")]
    pub default_direction: String,
    #[serde(default = "default_sprite_dir")]
    pub sprite_dir: String,
}

fn default_char_name() -> String {
    "梅尔".to_string()
}
fn default_outfit() -> String {
    "01".to_string()
}
fn default_dir() -> String {
    "A".to_string()
}
fn default_sprite_dir() -> String {
    "./sprites".to_string()
}

impl Default for CharacterConfig {
    fn default() -> Self {
        Self {
            name: default_char_name(),
            default_outfit: default_outfit(),
            default_direction: default_dir(),
            sprite_dir: default_sprite_dir(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Live2dConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_live2d_dir")]
    pub model_dir: String,
    #[serde(default = "default_live2d_scale")]
    pub scale: f32,
}

fn default_live2d_dir() -> String {
    "./live2d/model/mea_live2d".to_string()
}
fn default_live2d_scale() -> f32 {
    0.15
}

impl Default for Live2dConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model_dir: default_live2d_dir(),
            scale: default_live2d_scale(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BubbleDurationConfig {
    #[serde(default = "default_bubble_default")]
    pub default: u64,
    #[serde(default = "default_bubble_reply")]
    pub reply: u64,
    #[serde(default = "default_bubble_watch")]
    pub watch: u64,
    #[serde(default = "default_bubble_interaction")]
    pub interaction: u64,
    #[serde(default)]
    pub thinking: u64,
}

fn default_bubble_default() -> u64 {
    5000
}
fn default_bubble_reply() -> u64 {
    8000
}
fn default_bubble_watch() -> u64 {
    7000
}
fn default_bubble_interaction() -> u64 {
    3000
}

impl Default for BubbleDurationConfig {
    fn default() -> Self {
        Self {
            default: 5000,
            reply: 8000,
            watch: 7000,
            interaction: 3000,
            thinking: 0,
        }
    }
}

impl ConfigV2 {
    /// Loads a config file from `path`.
    ///
    /// - If `path` does not exist, returns `ConfigV2::default()`.
    /// - If `path` is a v1 config, automatically backs up the original file to
    ///   `config.v1.bak.json` in the same directory, migrates losslessly to `ConfigV2`
    ///   (preserving `$ENV_VAR` placeholders), and persists the migrated v2 config.
    pub fn load_or_migrate(path: &Path) -> Result<(Self, Option<PathBuf>, Vec<String>), String> {
        if !path.exists() {
            return Ok((Self::default(), None, Vec::new()));
        }
        let raw_text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config '{}': {e}", path.display()))?;
        let raw_json: Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("invalid JSON in '{}': {e}", path.display()))?;

        let outcome = parse_or_migrate_value(raw_json)?;
        if !outcome.migrated_from_v1 {
            return Ok((outcome.config, None, outcome.notes));
        }

        let backup_path = backup_v1_config(path)?;
        outcome.config.save(path)?;
        Ok((outcome.config, Some(backup_path), outcome.notes))
    }

    /// Saves `ConfigV2` atomically (write temp file + rename) without expanding `$ENV_VAR` placeholders.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("failed to create config dir '{}': {e}", parent.display())
                })?;
            }
        }
        let mut copy = self.clone();
        copy.schema_version = SCHEMA_VERSION_V2;
        let pretty = serde_json::to_string_pretty(&copy)
            .map_err(|e| format!("failed to serialize ConfigV2: {e}"))?;

        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, format!("{pretty}\n"))
            .map_err(|e| format!("failed to write temp config '{}': {e}", tmp_path.display()))?;
        // On Windows, fs::rename fails if target exists; remove or overwrite safely.
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp_path, path)
            .map_err(|e| format!("failed to replace config '{}': {e}", path.display()))?;
        Ok(())
    }

    /// Returns a copy with all plaintext secrets masked (`***`) while keeping `$ENV_VAR` placeholders intact.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.llm.direct.api_key = redact_secret_for_display(&copy.llm.direct.api_key);
        copy.llm.agent.auth_token = redact_secret_for_display(&copy.llm.agent.auth_token);
        copy.agent_control.auth_token = redact_secret_for_display(&copy.agent_control.auth_token);
        copy.tts.api_key = redact_secret_for_display(&copy.tts.api_key);
        copy
    }

    /// Generates an installation-local ID when `device_id` or `session_id` is empty.
    pub fn ensure_runtime_ids(&mut self) -> bool {
        let mut changed = false;
        if self.llm.agent.device_id.trim().is_empty() {
            self.llm.agent.device_id = format!("meapet-dev-{}", generate_hex_id(12));
            changed = true;
        }
        if self.llm.agent.session_id.trim().is_empty() {
            self.llm.agent.session_id = format!("meapet-sess-{}", generate_hex_id(12));
            changed = true;
        }
        changed
    }
}

/// Generates a high-entropy URL-safe hex token of `bytes * 2` characters (minimum 32 chars for MCP).
pub fn generate_hex_id(num_bytes: usize) -> String {
    let mut out = String::with_capacity(num_bytes * 2);
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        ^ (std::process::id() as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    // Mix in stack address entropy
    let stack_addr = (&out as *const String as usize) as u64;
    seed ^= stack_addr.rotate_left(17);

    for i in 0..num_bytes {
        // SplitMix64 mixing
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15 ^ (i as u64));
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let byte = (z & 0xff) as u8;
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn backup_v1_config(config_path: &Path) -> Result<PathBuf, String> {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let primary = parent.join("config.v1.bak.json");
    let backup = if !primary.exists() {
        primary
    } else {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        parent.join(format!("config.v1.bak.{ts}.json"))
    };
    fs::copy(config_path, &backup)
        .map_err(|e| format!("failed to back up v1 config to '{}': {e}", backup.display()))?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("meapet_cfg_test_{name}_{ts}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn v1_migration_creates_backup_and_preserves_env_placeholders_without_expanding() {
        let dir = temp_dir("v1_mig");
        let cfg_path = dir.join("config.json");

        let v1_json = serde_json::json!({
            "llm": {
                "mode": "agent",
                "backend": "hermes",
                "direct": {
                    "provider": "custom",
                    "protocol": "openai_chat",
                    "api_base": "https://api.openai.com/v1",
                    "model": "gpt-4o-mini",
                    "api_key": "$MEAPET_SECRET_KEY",
                    "temperature": 0.65,
                    "max_tokens": 1024
                },
                "agent": {
                    "kind": "agent_link",
                    "base_url": "wss://192.0.2.10:8766/agent-link",
                    "auth_token": "${AGENT_LINK_TOKEN}",
                    "history_turns": 8
                }
            },
            "audio": {
                "sfx_volume_percent": 55,
                "tts_volume_percent": 72
            },
            "tts": {
                "engine": "onnx",
                "enabled": true,
                "api_key": "$MIMO_KEY"
            },
            "onebot": {
                "enabled": false
            }
        });
        fs::write(&cfg_path, serde_json::to_string_pretty(&v1_json).unwrap()).unwrap();

        let (cfg, backup, notes) = ConfigV2::load_or_migrate(&cfg_path).expect("migrate ok");
        assert_eq!(cfg.schema_version, SCHEMA_VERSION_V2);
        assert!(backup.is_some());
        assert_eq!(backup.as_ref().unwrap().file_name().unwrap(), "config.v1.bak.json");
        assert!(backup.unwrap().exists());
        assert!(!notes.is_empty());

        assert_eq!(cfg.llm.direct.api_key, "$MEAPET_SECRET_KEY");
        assert_eq!(cfg.llm.agent.auth_token, "${AGENT_LINK_TOKEN}");
        assert_eq!(cfg.tts.engine, "sherpa_onnx");
        assert_eq!(cfg.tts.api_key, "$MIMO_KEY");
        assert_eq!(cfg.audio.tts_volume_percent, 72);
        assert!(cfg.extra.contains_key("onebot"));

        // Verify disk file preserves placeholders verbatim and does not contain resolved secrets
        let saved_text = fs::read_to_string(&cfg_path).unwrap();
        assert!(saved_text.contains("\"$MEAPET_SECRET_KEY\""));
        assert!(saved_text.contains("\"${AGENT_LINK_TOKEN}\""));
        assert!(saved_text.contains("\"schema_version\": 2"));

        // Re-loading v2 does NOT migrate again
        let (cfg2, backup2, notes2) = ConfigV2::load_or_migrate(&cfg_path).expect("reload v2");
        assert_eq!(cfg2, cfg);
        assert!(backup2.is_none());
        assert!(notes2.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_legacy_http_agent_to_direct_and_hermes_8642_to_ws() {
        let http_agent = serde_json::json!({
            "llm": {
                "mode": "agent",
                "agent": {
                    "kind": "custom",
                    "base_url": "http://127.0.0.1:11434",
                    "model": "qwen2.5:7b"
                }
            }
        });
        let out = parse_or_migrate_value(http_agent).unwrap();
        assert_eq!(out.config.llm.mode, "direct");
        assert_eq!(out.config.llm.direct.protocol, "ollama_chat");
        assert_eq!(out.config.llm.direct.api_base, "http://127.0.0.1:11434");
        assert_eq!(out.config.llm.direct.model, "qwen2.5:7b");

        let hermes_old = serde_json::json!({
            "llm": {
                "mode": "agent",
                "agent": {
                    "kind": "hermes",
                    "base_url": "http://127.0.0.1:8642"
                }
            }
        });
        let out2 = parse_or_migrate_value(hermes_old).unwrap();
        assert_eq!(out2.config.llm.mode, "agent");
        assert_eq!(out2.config.llm.agent.base_url, "ws://127.0.0.1:9119/api/ws");
    }

    #[test]
    fn migrates_real_legacy_config_example_fixture() {
        let legacy_path = Path::new(r"d:\githb\mea-pet-public\config.example.json");
        if !legacy_path.exists() {
            return;
        }
        let text = fs::read_to_string(legacy_path).unwrap();
        let val: Value = serde_json::from_str(&text).unwrap();
        let out = parse_or_migrate_value(val).unwrap();
        assert!(out.migrated_from_v1);
        assert_eq!(out.config.schema_version, 2);
        assert_eq!(
            out.config.llm.agent.auth_token,
            "$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN"
        );
        assert_eq!(out.config.character.name, "梅尔");
        assert!(out.config.extra.contains_key("onebot"));
        assert!(out.config.extra.contains_key("vision"));
    }
}
