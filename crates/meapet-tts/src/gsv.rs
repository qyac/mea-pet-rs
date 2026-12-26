//! Dedicated external GPT-SoVITS subprocess backend (`gsv_infer.py`, Phase 3C).
//!
//! Preserves legacy MeaPet invariants:
//! - Strictly serialized inference via a mutex (zero concurrent GSV subprocesses).
//! - Deterministic sampling seed (`GSV_INFER_SEED = 0`).
//! - Per-language reference audio map (`zh` / `ja` / `en`) with automatic sidecar `.txt` fallback.
//! - Honest `--doctor` status reporting (`Ready` / `MissingPython` / `MissingScript` / `MissingWeights`).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

use meapet_audio::parse_wav_info;
use meapet_protocol::canonical_tts_language;
use serde::{Deserialize, Serialize};

/// Deterministic inference seed matching legacy `gsv.py` (`GSV_INFER_SEED = 0`).
pub const GSV_INFER_SEED: i64 = 0;

/// Per-language reference audio configuration for GPT-SoVITS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GsvReferenceAudio {
    pub path: String,
    pub text: String,
}

/// Configuration for [`GptSovitsBackend`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GsvConfig {
    pub python_exe: Option<PathBuf>,
    pub infer_script: Option<PathBuf>,
    pub gsv_root: Option<PathBuf>,
    pub gpt_path: Option<PathBuf>,
    pub sovits_path: Option<PathBuf>,
    pub timeout_seconds: u64,
    pub top_k: u32,
    pub top_p: f32,
    pub temperature: f32,
    pub speed: f32,
    pub sample_steps: u32,
    pub reference_audios: BTreeMap<String, GsvReferenceAudio>,
}

impl Default for GsvConfig {
    fn default() -> Self {
        Self {
            python_exe: None,
            infer_script: None,
            gsv_root: None,
            gpt_path: None,
            sovits_path: None,
            timeout_seconds: 120,
            top_k: 5,
            top_p: 1.0,
            temperature: 1.0,
            speed: 1.0,
            sample_steps: 32,
            reference_audios: BTreeMap::new(),
        }
    }
}

/// Honest diagnostics for GPT-SoVITS readiness in `--doctor --doctor-format json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GsvStatus {
    Ready {
        python: String,
        script: String,
        reference_languages: Vec<String>,
    },
    MissingPython {
        path: String,
    },
    MissingScript {
        path: String,
    },
    MissingWeights {
        detail: String,
    },
}

/// Synthesized GPT-SoVITS WAV output.
#[derive(Clone, Debug)]
pub struct GsvAudioOutput {
    pub wav_bytes: Vec<u8>,
    pub sample_rate: u32,
    pub duration_ms: u64,
    pub synthesis_ms: u64,
}

/// Maps canonical language codes to GPT-SoVITS label strings.
pub fn gsv_language_label(lang: &str) -> &'static str {
    match canonical_tts_language(lang).as_str() {
        "ja" | "jp" => "日文",
        "en" => "英文",
        _ => "中文",
    }
}

/// Resolves `(ref_wav_path, prompt_text, ref_lang_label)` for `voice_language`, falling back
/// to a sidecar `.txt` next to the WAV when `text` is empty.
pub fn resolve_reference_audio(
    refs: &BTreeMap<String, GsvReferenceAudio>,
    voice_language: &str,
) -> Option<(String, String, &'static str)> {
    let target = canonical_tts_language(voice_language);
    let keys: Vec<&str> = match target.as_str() {
        "ja" | "jp" => vec!["ja", "jp"],
        "en" => vec!["en"],
        _ => vec!["zh", "zh-cn", "cn"],
    };

    let chosen = keys
        .iter()
        .find_map(|k| refs.get(*k).map(|r| (*k, r)))
        .or_else(|| refs.iter().next().map(|(k, r)| (k.as_str(), r)))?;

    let wav_path = chosen.1.path.trim();
    if wav_path.is_empty() {
        return None;
    }
    let mut prompt_text = chosen.1.text.trim().to_string();
    if prompt_text.is_empty() {
        let sidecar = Path::new(wav_path).with_extension("txt");
        if let Ok(txt) = fs::read_to_string(&sidecar) {
            prompt_text = txt.trim().to_string();
        }
    }
    Some((wav_path.to_string(), prompt_text, gsv_language_label(chosen.0)))
}

/// Probes GPT-SoVITS readiness honestly without executing inference.
pub fn probe_gsv(cfg: &GsvConfig) -> GsvStatus {
    let Some(ref py) = cfg.python_exe else {
        return GsvStatus::MissingPython {
            path: "(unconfigured)".to_string(),
        };
    };
    if py.as_os_str().is_empty() || !py.is_file() {
        return GsvStatus::MissingPython {
            path: py.display().to_string(),
        };
    }
    let Some(ref script) = cfg.infer_script else {
        return GsvStatus::MissingScript {
            path: "(unconfigured)".to_string(),
        };
    };
    if script.as_os_str().is_empty() || !script.is_file() {
        return GsvStatus::MissingScript {
            path: script.display().to_string(),
        };
    }
    if let Some(ref gpt) = cfg.gpt_path {
        if !gpt.as_os_str().is_empty() && !gpt.is_file() {
            return GsvStatus::MissingWeights {
                detail: format!("missing GPT weights: {}", gpt.display()),
            };
        }
    }
    if let Some(ref sovits) = cfg.sovits_path {
        if !sovits.as_os_str().is_empty() && !sovits.is_file() {
            return GsvStatus::MissingWeights {
                detail: format!("missing SoVITS weights: {}", sovits.display()),
            };
        }
    }
    let langs: Vec<String> = cfg.reference_audios.keys().cloned().collect();
    GsvStatus::Ready {
        python: py.display().to_string(),
        script: script.display().to_string(),
        reference_languages: langs,
    }
}

/// Serialized GPT-SoVITS subprocess runner.
pub struct GptSovitsBackend {
    config: GsvConfig,
    infer_lock: Mutex<()>,
}

impl GptSovitsBackend {
    pub fn new(config: GsvConfig) -> Self {
        Self {
            config,
            infer_lock: Mutex::new(()),
        }
    }

    pub fn synthesize(&self, text: &str, voice_language: &str) -> Result<GsvAudioOutput, String> {
        let _guard = self.infer_lock.lock().unwrap_or_else(|e| e.into_inner());
        let py = self
            .config
            .python_exe
            .as_ref()
            .filter(|p| p.is_file())
            .ok_or_else(|| "未配置有效的 GPT-SoVITS Python 解释器路径".to_string())?;
        let script = self
            .config
            .infer_script
            .as_ref()
            .filter(|p| p.is_file())
            .ok_or_else(|| "未配置有效的 gsv_infer.py 脚本路径".to_string())?;

        let (ref_wav, ref_text, ref_lang_label) =
            resolve_reference_audio(&self.config.reference_audios, voice_language)
                .unwrap_or_else(|| (String::new(), String::new(), gsv_language_label(voice_language)));

        let tmp_wav = std::env::temp_dir().join(format!(
            "meapet_gsv_{}_{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));

        let payload = serde_json::json!({
            "ref_wav": ref_wav,
            "prompt_text": ref_text,
            "prompt_language": ref_lang_label,
            "text": text,
            "text_language": gsv_language_label(voice_language),
            "gpt_path": self.config.gpt_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            "sovits_path": self.config.sovits_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            "gsv_root": self.config.gsv_root.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            "top_k": self.config.top_k,
            "top_p": self.config.top_p,
            "temperature": self.config.temperature,
            "speed": self.config.speed,
            "sample_steps": self.config.sample_steps,
            "seed": GSV_INFER_SEED,
            "output_wav": tmp_wav.display().to_string(),
        });

        let started = Instant::now();
        let mut cmd = Command::new(py);
        cmd.arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 GPT-SoVITS 子进程失败: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.to_string().as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 GPT-SoVITS 子进程失败: {e}"))?;

        if !output.status.success() {
            let _ = fs::remove_file(&tmp_wav);
            return Err(format!(
                "GPT-SoVITS 推理子进程异常退出 (code={:?})",
                output.status.code()
            ));
        }

        let stdout_str = String::from_utf8_lossy(&output.stdout);
        let last_line = stdout_str
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .ok_or_else(|| "GPT-SoVITS 子进程未输出 JSON 结果".to_string())?;
        let parsed: serde_json::Value = serde_json::from_str(last_line)
            .map_err(|e| format!("GPT-SoVITS 返回 JSON 无效: {e}"))?;
        if parsed.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
            let _ = fs::remove_file(&tmp_wav);
            let err = parsed
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            return Err(format!("GPT-SoVITS 推理失败: {err}"));
        }

        let wav_bytes = fs::read(&tmp_wav)
            .map_err(|e| format!("读取 GPT-SoVITS 输出 WAV 失败: {e}"))?;
        let _ = fs::remove_file(&tmp_wav);
        let info = parse_wav_info(&wav_bytes).map_err(|e| format!("解析 GSV WAV 失败: {e}"))?;
        Ok(GsvAudioOutput {
            wav_bytes,
            sample_rate: info.sample_rate,
            duration_ms: info.duration_ms,
            synthesis_ms: started.elapsed().as_millis() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_per_language_reference_audio_with_sidecar_txt_fallback() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("meapet_gsv_ref_{ts}"));
        fs::create_dir_all(&dir).unwrap();
        let ja_wav = dir.join("jp_neutral.wav");
        let ja_txt = dir.join("jp_neutral.txt");
        fs::write(&ja_wav, b"RIFF").unwrap();
        fs::write(&ja_txt, "こんにちは、テストです。").unwrap();

        let mut map = BTreeMap::new();
        map.insert(
            "jp".to_string(),
            GsvReferenceAudio {
                path: ja_wav.display().to_string(),
                text: String::new(), // should load from sidecar .txt!
            },
        );
        map.insert(
            "zh".to_string(),
            GsvReferenceAudio {
                path: dir.join("zh_neutral.wav").display().to_string(),
                text: "中文参考文本".to_string(),
            },
        );

        let (p_ja, t_ja, l_ja) = resolve_reference_audio(&map, "ja").unwrap();
        assert_eq!(p_ja, ja_wav.display().to_string());
        assert_eq!(t_ja, "こんにちは、テストです。");
        assert_eq!(l_ja, "日文");

        let (_, t_zh, l_zh) = resolve_reference_audio(&map, "zh-CN").unwrap();
        assert_eq!(t_zh, "中文参考文本");
        assert_eq!(l_zh, "中文");

        let _ = fs::remove_dir_all(&dir);
    }
}
