//! Side-effect-free vision routing policy (`docs/backend-and-control.md` §7.1).

use meapet_config::{LlmConfig, VisionConfig};
use serde::{Deserialize, Serialize};
use url::Url;

const KNOWN_OLLAMA_VISION_MARKERS: &[&str] = &[
    "llava",
    "minicpm-v",
    "qwen2-vl",
    "qwen2.5-vl",
    "qwen3-vl",
    "qwen3.5",
    "vision",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionMode {
    Disabled,
    Inherit,
    Relay,
}

impl VisionMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inherit" => VisionMode::Inherit,
            "relay" => VisionMode::Relay,
            _ => VisionMode::Disabled,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            VisionMode::Disabled => "disabled",
            VisionMode::Inherit => "inherit",
            VisionMode::Relay => "relay",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionRoute {
    pub mode: VisionMode,
    pub available: bool,
    pub reason: String,
}

/// Returns `true` if `endpoint` points strictly to a loopback host (`127.0.0.1`, `::1`, `localhost`).
pub fn is_local_endpoint(endpoint: &str) -> bool {
    let Ok(parsed) = Url::parse(endpoint.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    clean
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Checks whether the configured main reply model supports image inputs for `inherit` mode.
pub fn main_model_supports_vision(vision: &VisionConfig, llm: &LlmConfig) -> bool {
    if vision.main_model_supports_images {
        return true;
    }
    if llm.mode.eq_ignore_ascii_case("agent") {
        return false;
    }
    let api_lower = llm.direct.api_base.to_ascii_lowercase();
    if api_lower.contains("xiaomimimo") {
        return true;
    }
    if llm.direct.protocol.eq_ignore_ascii_case("ollama_chat") || api_lower.contains(":11434") {
        let model_lower = llm.direct.model.to_ascii_lowercase();
        return KNOWN_OLLAMA_VISION_MARKERS
            .iter()
            .any(|marker| model_lower.contains(marker));
    }
    false
}

/// Resolves the effective vision route with strict privacy & architecture guards.
pub fn resolve_vision_route(vision: &VisionConfig, llm: &LlmConfig) -> VisionRoute {
    let mode = VisionMode::parse(&vision.mode);
    if !vision.enabled || mode == VisionMode::Disabled {
        return VisionRoute {
            mode: VisionMode::Disabled,
            available: false,
            reason: "vision_disabled".to_string(),
        };
    }

    let is_agent = llm.mode.eq_ignore_ascii_case("agent");
    match mode {
        VisionMode::Disabled => VisionRoute {
            mode: VisionMode::Disabled,
            available: false,
            reason: "vision_disabled".to_string(),
        },
        VisionMode::Relay => {
            if is_agent {
                return VisionRoute {
                    mode,
                    available: false,
                    reason: "agent_relay_forbidden".to_string(),
                };
            }
            let backend = vision.backend.trim().to_ascii_lowercase();
            if !matches!(backend.as_str(), "ollama" | "mimo") {
                return VisionRoute {
                    mode,
                    available: false,
                    reason: "relay_backend_not_configured".to_string(),
                };
            }
            let endpoint = effective_relay_endpoint(vision);
            if !is_local_endpoint(&endpoint) && !vision.allow_cloud {
                return VisionRoute {
                    mode,
                    available: false,
                    reason: "cloud_vision_disallowed".to_string(),
                };
            }
            VisionRoute {
                mode,
                available: true,
                reason: String::new(),
            }
        }
        VisionMode::Inherit => {
            if !main_model_supports_vision(vision, llm) {
                return VisionRoute {
                    mode,
                    available: false,
                    reason: "main_model_vision_not_confirmed".to_string(),
                };
            }
            let main_endpoint = if is_agent {
                &llm.agent.base_url
            } else {
                &llm.direct.api_base
            };
            if !is_local_endpoint(main_endpoint) && !vision.allow_cloud {
                return VisionRoute {
                    mode,
                    available: false,
                    reason: "cloud_vision_disallowed".to_string(),
                };
            }
            VisionRoute {
                mode,
                available: true,
                reason: String::new(),
            }
        }
    }
}

pub fn effective_relay_endpoint(vision: &VisionConfig) -> String {
    let trimmed = vision.api_base.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    match vision.backend.trim().to_ascii_lowercase().as_str() {
        "ollama" => "http://127.0.0.1:11434".to_string(),
        "mimo" => "https://api.xiaomimimo.com/v1".to_string(),
        _ => String::new(),
    }
}
