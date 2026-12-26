//! Proactive screen observation scheduling & prompt helpers (Phase 3B).
//!
//! Privacy invariants:
//! - Disabled by default (`WatcherConfig::enabled == false`).
//! - Never bypasses `resolve_vision_route`, `allow_cloud`, or `ConsentBroker` per-shot approval.
//! - Skips automatic observations when the pet is in standby or an active conversation turn is running.

use meapet_config::WatcherConfig;
use serde::{Deserialize, Serialize};

use crate::observation::VisionObservation;

/// Deterministic next-interval calculation bounded by `[min_interval_ms, max_interval_ms]`.
pub fn compute_next_watch_delay_ms(cfg: &WatcherConfig, seed: u64) -> u64 {
    let min_ms = cfg.min_interval_ms.max(10_000);
    let max_ms = cfg.max_interval_ms.max(min_ms);
    let span = max_ms.saturating_sub(min_ms);
    if span == 0 {
        return min_ms;
    }
    // Simple splitmix-style mixer for unbiased jitter without extra RNG crates
    let mixed = seed
        .wrapping_add(0x9E37_79B9_7F4A_7C15)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    min_ms + (mixed % (span + 1))
}

/// Builds a gentle, non-intrusive watch prompt from an optional relay observation.
pub fn build_watch_prompt(
    cfg: &WatcherConfig,
    idle_minutes: f64,
    observation: Option<&VisionObservation>,
) -> String {
    let hint = cfg.prompt_hint.trim();
    let custom = if hint.is_empty() {
        String::new()
    } else {
        format!("\n附加观察偏好：{hint}")
    };
    if let Some(obs) = observation {
        if obs.sensitive {
            return "屏幕上出现了疑似隐私或敏感内容，请不要复述具体内容，只需温和关心主人注意休息（简短一句）。"
                .to_string();
        }
        format!(
            "（主动看屏观察 · 主人已安静约 {idle_minutes:.1} 分钟）\n当前屏幕观察摘要：{}\n应用：{} · 活动：{}\n请像桌宠伙伴一样用简短、温和的一两句话自然搭话，不要念出技术字段，也不要打断工作。{custom}",
            obs.summary,
            if obs.application.is_empty() { "未知" } else { &obs.application },
            if obs.activity.is_empty() { "未知" } else { &obs.activity },
        )
    } else {
        format!(
            "（主动看屏观察 · 主人已安静约 {idle_minutes:.1} 分钟）\n请结合附带的内存截图，像桌宠伙伴一样用简短、温和的一两句话自然搭话或提醒休息；如画面含隐私信息请直接忽略不要复述。{custom}"
        )
    }
}

/// Summary of watcher diagnostics for `--doctor` / panel status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatcherStatus {
    pub enabled: bool,
    pub min_interval_ms: u64,
    pub max_interval_ms: u64,
    pub idle_only: bool,
}

impl From<&WatcherConfig> for WatcherStatus {
    fn from(cfg: &WatcherConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            min_interval_ms: cfg.min_interval_ms,
            max_interval_ms: cfg.max_interval_ms,
            idle_only: cfg.idle_only,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_delay_stays_within_configured_bounds_and_sensitive_screens_are_redacted() {
        let cfg = WatcherConfig {
            enabled: true,
            min_interval_ms: 60_000,
            max_interval_ms: 120_000,
            idle_only: true,
            prompt_hint: String::new(),
        };
        for seed in 0..50u64 {
            let d = compute_next_watch_delay_ms(&cfg, seed);
            assert!((60_000..=120_000).contains(&d));
        }

        let sens = VisionObservation {
            summary: "password manager open".to_string(),
            application: "1Password".to_string(),
            activity: "auth".to_string(),
            notable_text: vec!["secret".to_string()],
            sensitive: true,
        };
        let prompt = build_watch_prompt(&cfg, 3.0, Some(&sens));
        assert!(!prompt.contains("password manager"));
        assert!(prompt.contains("隐私"));
    }
}
