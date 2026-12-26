//! Aggregated honest `--doctor --doctor-format json` diagnostics across all subsystems.
//!
//! Strictly distinguishes `ready`, `missing_*`, `blocked`, and `failed` states without leaking
//! secrets or producing fake greens (`HANDOFF.md` §1 & §5).

use meapet_audio::AudioDiagnostics;
use meapet_memory::MemoryDiagnostics;
use meapet_onebot::OneBotDoctorStatus;
use meapet_protocol::FrontendCapabilities;
use meapet_tts::TtsDoctorReport;
use meapet_vision::{VisionDoctorStatus, WatcherStatus};
use meapet_voice::VoiceDoctorReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDoctorReport {
    pub path: String,
    pub schema_version: u32,
    pub migrated_backup: Option<String>,
    pub mode: String,
    pub backend_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackendDoctorStatus {
    Ready {
        mode: String,
        protocol_or_kind: String,
        endpoint: String,
    },
    MissingApiKey {
        mode: String,
        protocol: String,
        endpoint: String,
    },
    AgentConnecting {
        kind: String,
        endpoint: String,
    },
    AgentFatal {
        kind: String,
        reason: String,
    },
    InvalidConfig {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpDoctorStatus {
    Disabled,
    SkippedForAgentLink,
    Running { endpoint: String },
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DoctorReport {
    pub doctor_schema_version: u32,
    pub overall_ready: bool,
    pub config: ConfigDoctorReport,
    pub memory: MemoryDiagnostics,
    pub backend: BackendDoctorStatus,
    pub companion_mcp: McpDoctorStatus,
    pub tts: TtsDoctorReport,
    pub audio: AudioDiagnostics,
    pub vision: VisionDoctorStatus,
    pub watcher: WatcherStatus,
    pub voice: VoiceDoctorReport,
    pub onebot: OneBotDoctorStatus,
    pub capabilities: FrontendCapabilities,
}
