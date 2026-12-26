//! Unified TTS policy router unifying `sherpa-onnx`, `vits_infer.py --serve`, and MiMo cloud TTS.
//!
//! Enforces `docs/backend-and-control.md` §6 language routing and honest `--doctor` reporting.
//! Failures always return structured errors so the presentation state machine immediately falls
//! back to text-only bubbles without blocking.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use meapet_protocol::{canonical_tts_language, ReplySegment};
use serde::{Deserialize, Serialize};

use crate::gsv::{probe_gsv, GptSovitsBackend, GsvConfig, GsvStatus};
use crate::mimo::{probe_mimo, MimoStatus, MimoTtsClient, MimoTtsConfig};
use crate::sherpa::{
    default_library_candidates, probe_sherpa, SherpaModelConfig, SherpaStatus, SherpaTtsEngine,
};
use crate::translation::{
    voice_text_language_relation, LanguageRelation, TranslationRouterConfig, TranslationService,
};
use crate::vits_subprocess::{
    VitsServeClient, VitsStatus, VitsSubprocessConfig, VitsSynthesisParams,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsEngineKind {
    Disabled,
    SherpaOnnx,
    VitsSubprocess,
    GptSovits,
    Mimo,
}

impl TtsEngineKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mimo" => TtsEngineKind::Mimo,
            "sherpa" | "sherpa_onnx" | "onnx" | "onnx_local" => TtsEngineKind::SherpaOnnx,
            "gpt_sovits" | "gsv" => TtsEngineKind::GptSovits,
            "vits" | "vits_subprocess" => TtsEngineKind::VitsSubprocess,
            _ => TtsEngineKind::Disabled,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            TtsEngineKind::Disabled => "disabled",
            TtsEngineKind::SherpaOnnx => "sherpa_onnx",
            TtsEngineKind::VitsSubprocess => "vits_subprocess",
            TtsEngineKind::GptSovits => "gpt_sovits",
            TtsEngineKind::Mimo => "mimo",
        }
    }
}

/// Configuration for [`TtsRouter`].
#[derive(Clone, Debug)]
pub struct TtsRouterConfig {
    pub enabled: bool,
    pub engine: TtsEngineKind,
    pub voice_lang: String,
    // sherpa-onnx
    pub sherpa_library_path: Option<PathBuf>,
    pub sherpa_model_dir: Option<PathBuf>,
    pub sherpa_speaker_id: i32,
    pub sherpa_speed: f32,
    pub sherpa_num_threads: i32,
    // vits_subprocess
    pub vits_python: Option<PathBuf>,
    pub vits_script: Option<PathBuf>,
    pub vits_model: Option<PathBuf>,
    pub vits_config: Option<PathBuf>,
    pub vits_speaker: String,
    // gpt_sovits
    pub gsv: GsvConfig,
    // mimo
    pub mimo: MimoTtsConfig,
    // cross-language non-LLM translation
    pub translation: TranslationRouterConfig,
}

impl Default for TtsRouterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            engine: TtsEngineKind::Disabled,
            voice_lang: "zh-CN".to_string(),
            sherpa_library_path: None,
            sherpa_model_dir: None,
            sherpa_speaker_id: 0,
            sherpa_speed: 1.0,
            sherpa_num_threads: 2,
            vits_python: None,
            vits_script: None,
            vits_model: None,
            vits_config: None,
            vits_speaker: "Mea".to_string(),
            gsv: GsvConfig::default(),
            mimo: MimoTtsConfig::default(),
            translation: TranslationRouterConfig::default(),
        }
    }
}

/// Synthesized WAV bytes + timing ready for `meapet-audio::AudioPlayer`.
#[derive(Clone, Debug)]
pub struct RoutedAudio {
    pub wav_bytes: Vec<u8>,
    pub sample_rate: u32,
    pub duration_ms: u64,
    pub synthesis_ms: u64,
    pub engine: TtsEngineKind,
}

/// Honest diagnostics across all 4 TTS backends for `--doctor --doctor-format json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TtsDoctorReport {
    pub enabled: bool,
    pub active_engine: String,
    pub sherpa_onnx: SherpaStatus,
    pub vits_subprocess: VitsStatus,
    pub gpt_sovits: GsvStatus,
    pub mimo: MimoStatus,
}

/// Unified TTS router with lazy backend initialization, strict language gating,
/// and optional non-LLM cross-language translation.
pub struct TtsRouter {
    config: TtsRouterConfig,
    sherpa_engine: Mutex<Option<SherpaTtsEngine>>,
    vits_client: Mutex<Option<VitsServeClient>>,
    gsv_backend: Mutex<Option<GptSovitsBackend>>,
    mimo_client: Mutex<Option<MimoTtsClient>>,
    translator: TranslationService,
}

impl TtsRouter {
    pub fn new(config: TtsRouterConfig) -> Self {
        let translator = TranslationService::new(&config.translation);
        Self {
            config,
            sherpa_engine: Mutex::new(None),
            vits_client: Mutex::new(None),
            gsv_backend: Mutex::new(None),
            mimo_client: Mutex::new(None),
            translator,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled && self.config.engine != TtsEngineKind::Disabled
    }

    pub fn active_engine(&self) -> TtsEngineKind {
        self.config.engine
    }

    /// Returns languages supported by the active engine for `FrontendCapabilities`.
    pub fn supported_languages(&self) -> Vec<String> {
        if !self.is_enabled() {
            return Vec::new();
        }
        match self.config.engine {
            TtsEngineKind::Disabled => Vec::new(),
            TtsEngineKind::Mimo => vec!["zh-CN".to_string(), "en".to_string(), "ja".to_string()],
            TtsEngineKind::SherpaOnnx => vec!["zh-CN".to_string(), "en".to_string()],
            TtsEngineKind::VitsSubprocess => vec!["ja".to_string(), "zh-CN".to_string()],
            TtsEngineKind::GptSovits => vec!["zh-CN".to_string(), "ja".to_string(), "en".to_string()],
        }
    }

    /// Checks whether the active engine directly supports `voice_language`.
    pub fn supports_language(&self, voice_language: &str) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let target = canonical_tts_language(voice_language);
        if target.is_empty() {
            return true;
        }
        self.supported_languages()
            .iter()
            .any(|lang| canonical_tts_language(lang) == target)
    }

    /// Synthesizes one [`ReplySegment`] via the configured engine, applying configured
    /// cross-language non-LLM translation rules when `prefer_model_target_lang` or
    /// `translate_when_unsupported` is enabled.
    /// Returns `Ok(None)` when TTS is disabled or skipped by language policy.
    pub async fn synthesize_segment(
        &self,
        segment: &ReplySegment,
    ) -> Result<Option<RoutedAudio>, String> {
        if !self.is_enabled() {
            return Ok(None);
        }
        let raw_text = segment.voice_text.trim();
        if raw_text.is_empty() {
            return Ok(None);
        }

        let mut effective = segment.clone();
        let target_cfg_lang = canonical_tts_language(&self.config.voice_lang);
        let seg_lang = canonical_tts_language(&segment.voice_language);

        // Rule 1: `prefer_model_target_lang` checks voice_language & script alignment vs configured voice_lang
        if self.config.translation.prefer_model_target_lang && !target_cfg_lang.is_empty() {
            let lang_mismatch = !seg_lang.is_empty() && seg_lang != target_cfg_lang;
            let script_mismatch =
                voice_text_language_relation(raw_text, &target_cfg_lang) == LanguageRelation::Mismatch;
            if lang_mismatch || script_mismatch {
                if let Some(translated) = self
                    .translator
                    .translate(raw_text, &segment.voice_language, &self.config.voice_lang)
                    .await
                {
                    effective.voice_text = translated;
                    effective.voice_language = self.config.voice_lang.clone();
                }
            }
        }

        // Rule 2: `translate_when_unsupported` translates if engine cannot speak effective.voice_language
        if !self.supports_language(&effective.voice_language) {
            if self.config.translation.translate_when_unsupported {
                let fallback_target = self
                    .supported_languages()
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| self.config.voice_lang.clone());
                if let Some(translated) = self
                    .translator
                    .translate(&effective.voice_text, &effective.voice_language, &fallback_target)
                    .await
                {
                    effective.voice_text = translated;
                    effective.voice_language = fallback_target;
                } else {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        }

        let text = effective.voice_text.trim();
        if text.is_empty() {
            return Ok(None);
        }

        match self.config.engine {
            TtsEngineKind::Disabled => Ok(None),
            TtsEngineKind::Mimo => self.synth_mimo(&effective).await.map(Some),
            TtsEngineKind::SherpaOnnx => self.synth_sherpa(text).map(Some),
            TtsEngineKind::VitsSubprocess => self.synth_vits(text).map(Some),
            TtsEngineKind::GptSovits => self.synth_gsv(text, &effective.voice_language).map(Some),
        }
    }

    fn synth_gsv(&self, text: &str, voice_language: &str) -> Result<RoutedAudio, String> {
        let mut guard = self.gsv_backend.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(GptSovitsBackend::new(self.config.gsv.clone()));
        }
        let backend = guard.as_ref().unwrap();
        let out = backend.synthesize(text, voice_language)?;
        Ok(RoutedAudio {
            wav_bytes: out.wav_bytes,
            sample_rate: out.sample_rate,
            duration_ms: out.duration_ms,
            synthesis_ms: out.synthesis_ms,
            engine: TtsEngineKind::GptSovits,
        })
    }

    async fn synth_mimo(&self, segment: &ReplySegment) -> Result<RoutedAudio, String> {
        let client = {
            let mut guard = self.mimo_client.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = Some(MimoTtsClient::new(self.config.mimo.clone())?);
            }
            // Build lightweight cloneable client config or call directly:
            // MimoTtsClient holds reqwest::Client (Arc internally), so construct once if needed.
            guard.take()
        };
        let client = client.ok_or_else(|| "MiMo client unavailable".to_string())?;
        let res = client
            .synthesize(
                &segment.voice_text,
                &segment.voice_language,
                &segment.mood,
                &segment.tts_style,
            )
            .await;
        // Return client to cache
        *self.mimo_client.lock().unwrap_or_else(|e| e.into_inner()) = Some(client);
        let out = res?;
        Ok(RoutedAudio {
            wav_bytes: out.wav_bytes,
            sample_rate: out.sample_rate,
            duration_ms: out.duration_ms,
            synthesis_ms: out.synthesis_ms,
            engine: TtsEngineKind::Mimo,
        })
    }

    fn synth_sherpa(&self, text: &str) -> Result<RoutedAudio, String> {
        let mut guard = self.sherpa_engine.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            let candidates = self.sherpa_library_candidates();
            let model_dir = self
                .config
                .sherpa_model_dir
                .as_deref()
                .ok_or_else(|| "未配置 sherpa-onnx 模型目录".to_string())?;
            let mut model_cfg =
                SherpaModelConfig::from_vits_dir(model_dir).map_err(|e| e.to_string())?;
            model_cfg.num_threads = self.config.sherpa_num_threads.max(1);
            let engine = SherpaTtsEngine::load(&candidates, &model_cfg).map_err(|e| e.to_string())?;
            *guard = Some(engine);
        }
        let engine = guard.as_ref().unwrap();
        let audio = engine
            .synthesize(text, self.config.sherpa_speaker_id, self.config.sherpa_speed)
            .map_err(|e| e.to_string())?;
        Ok(RoutedAudio {
            wav_bytes: audio.to_wav_bytes(),
            sample_rate: audio.sample_rate,
            duration_ms: audio.duration_ms,
            synthesis_ms: audio.synthesis_ms,
            engine: TtsEngineKind::SherpaOnnx,
        })
    }

    fn synth_vits(&self, text: &str) -> Result<RoutedAudio, String> {
        let mut guard = self.vits_client.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            let py = self
                .config
                .vits_python
                .clone()
                .ok_or_else(|| "未配置 vits_python 路径".to_string())?;
            let script = self
                .config
                .vits_script
                .clone()
                .ok_or_else(|| "未配置 vits_infer.py 脚本路径".to_string())?;
            let mut cfg = VitsSubprocessConfig::new(py, script);
            cfg.model_path = self.config.vits_model.clone();
            cfg.config_path = self.config.vits_config.clone();
            cfg.default_speaker = self.config.vits_speaker.clone();
            *guard = Some(VitsServeClient::new(cfg));
        }
        let client = guard.as_mut().unwrap();
        let tmp_wav = std::env::temp_dir().join(format!(
            "meapet_vits_{}_{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let params = VitsSynthesisParams {
            speaker: Some(self.config.vits_speaker.clone()),
            ..VitsSynthesisParams::default()
        };
        let res = client
            .synthesize_to_wav(text, &tmp_wav, &params)
            .map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp_wav);
        let out = res?;
        Ok(RoutedAudio {
            wav_bytes: out.wav_bytes,
            sample_rate: out.sample_rate,
            duration_ms: out.duration_ms,
            synthesis_ms: out.synthesis_ms,
            engine: TtsEngineKind::VitsSubprocess,
        })
    }

    fn sherpa_library_candidates(&self) -> Vec<PathBuf> {
        default_library_candidates(
            self.config
                .sherpa_library_path
                .as_deref()
                .filter(|p| !p.as_os_str().is_empty()),
        )
    }

    /// Shuts down any running external subprocess (e.g., `vits_infer.py --serve`) cleanly.
    pub fn stop_workers(&self) {
        if let Some(mut vits) = self
            .vits_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            vits.cancel_and_stop();
        }
    }

    /// Runs honest diagnostics across all three engines without faking readiness.
    pub fn doctor_report(&self) -> TtsDoctorReport {
        let sherpa_onnx = probe_sherpa(
            &self.sherpa_library_candidates(),
            self.config
                .sherpa_model_dir
                .as_deref()
                .filter(|p| !p.as_os_str().is_empty()),
        );

        let vits_subprocess = match (&self.config.vits_python, &self.config.vits_script) {
            (Some(py), Some(script))
                if !py.as_os_str().is_empty() && !script.as_os_str().is_empty() =>
            {
                let mut cfg = VitsSubprocessConfig::new(py.clone(), script.clone());
                cfg.model_path = self.config.vits_model.clone();
                cfg.config_path = self.config.vits_config.clone();
                VitsServeClient::probe(cfg)
            }
            (None, _) => VitsStatus::MissingPython {
                path: "(unconfigured)".to_string(),
            },
            (Some(py), _) if py.as_os_str().is_empty() => VitsStatus::MissingPython {
                path: "(unconfigured)".to_string(),
            },
            _ => VitsStatus::MissingScript {
                path: "(unconfigured)".to_string(),
            },
        };

        let gpt_sovits = probe_gsv(&self.config.gsv);
        let mimo = probe_mimo(&self.config.mimo);

        TtsDoctorReport {
            enabled: self.config.enabled,
            active_engine: self.config.engine.as_str().to_string(),
            sherpa_onnx,
            vits_subprocess,
            gpt_sovits,
            mimo,
        }
    }
}

/// Helper to build optional `PathBuf` from non-empty string.
pub fn non_empty_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(Path::new(trimmed).to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_router_returns_none_and_honest_doctor_report() {
        let router = TtsRouter::new(TtsRouterConfig::default());
        assert!(!router.is_enabled());
        let seg = ReplySegment::new("你好", "你好", "zh-CN", "neutral", "", 0);
        assert!(router.synthesize_segment(&seg).await.unwrap().is_none());

        let report = router.doctor_report();
        assert!(!report.enabled);
        assert_eq!(report.active_engine, "disabled");
        assert_eq!(report.mimo, MimoStatus::MissingApiKey);
    }
}
