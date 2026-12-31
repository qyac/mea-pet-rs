//! Serialized native Rust GPT-SoVITS inference with a bounded, isolated worker.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;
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
    pub gsv_root: Option<PathBuf>,
    #[serde(default)]
    pub bundled_reference_dir: Option<PathBuf>,
    pub timeout_seconds: u64,
    pub top_k: u32,
    pub top_p: f32,
    pub temperature: f32,
    pub reference_audios: BTreeMap<String, GsvReferenceAudio>,
}

impl Default for GsvConfig {
    fn default() -> Self {
        Self {
            gsv_root: None,
            bundled_reference_dir: None,
            timeout_seconds: 120,
            top_k: 5,
            top_p: 1.0,
            temperature: 1.0,
            reference_audios: BTreeMap::new(),
        }
    }
}

/// Honest diagnostics for GPT-SoVITS readiness in `--doctor --doctor-format json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GsvStatus {
    Configured {
        model_dir: String,
        reference_languages: Vec<String>,
    },
    MissingWorker {
        path: String,
    },
    MissingReference,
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
        .filter_map(|k| refs.get(*k).map(|r| (*k, r)))
        .chain(refs.iter().map(|(k, r)| (k.as_str(), r)))
        .find(|(_, r)| Path::new(r.path.trim()).is_file())?;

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
    Some((
        wav_path.to_string(),
        prompt_text,
        gsv_language_label(chosen.0),
    ))
}

fn reference_for_mood(
    cfg: &GsvConfig,
    language: &str,
    mood: &str,
) -> Option<(String, String, &'static str)> {
    let base = resolve_reference_audio(&cfg.reference_audios, language)?;
    let tone = match mood {
        "sad" | "melancholy" | "shy" | "embarrassed" | "teary" | "wistful" => "soft",
        "annoyed" | "angry" => "clam",
        _ => return Some(base),
    };
    // Only select sibling files for the local bundled voice. Explicit user clips stay paired
    // with their original prompt, including when the filenames happen to match.
    let Some(dir) = &cfg.bundled_reference_dir else {
        return Some(base);
    };
    let lang = canonical_tts_language(language);
    let path = dir.join(format!("{lang}_{tone}.wav"));
    if path.is_file() {
        if let Ok(prompt) = fs::read_to_string(path.with_extension("txt")) {
            if !prompt.trim().is_empty() {
                return Some((
                    path.display().to_string(),
                    prompt.trim().to_string(),
                    gsv_language_label(&lang),
                ));
            }
        }
    }
    Some(base)
}

fn worker_path() -> Option<PathBuf> {
    let name = format!("gpt_sovits_demo{}", std::env::consts::EXE_SUFFIX);
    Some(
        std::env::current_exe()
            .ok()?
            .parent()?
            .join("gpt-sovits")
            .join(name),
    )
}

pub const GSV_FILES: &[&str] = &[
    "bert.onnx",
    "ssl.onnx",
    "sv.onnx",
    "g2pW.onnx",
    "vits.onnx",
    "t2s_encoder.onnx",
    "t2s_fs_decoder.onnx",
    "t2s_s_decoder.onnx",
];

pub fn probe_gsv(cfg: &GsvConfig) -> GsvStatus {
    let Some(root) = &cfg.gsv_root else {
        return GsvStatus::MissingWeights {
            detail: "请指定 GPT-SoVITS ONNX 模型目录".into(),
        };
    };
    for file in GSV_FILES {
        if !root.join(file).is_file() {
            return GsvStatus::MissingWeights {
                detail: format!("缺少 {file}"),
            };
        }
    }
    let worker = worker_path().unwrap_or_default();
    if !worker.is_file() {
        return GsvStatus::MissingWorker {
            path: worker.display().to_string(),
        };
    }
    let langs: Vec<_> = cfg
        .reference_audios
        .iter()
        .filter(|(_, v)| {
            let p = Path::new(v.path.trim());
            p.is_file() && (!v.text.trim().is_empty() || p.with_extension("txt").is_file())
        })
        .map(|(k, _)| k.clone())
        .collect();
    if langs.is_empty() {
        return GsvStatus::MissingReference;
    }
    GsvStatus::Configured {
        model_dir: root.display().to_string(),
        reference_languages: langs,
    }
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("speech.wav"));
        let _ = fs::remove_dir(&self.0);
    }
}

pub struct GptSovitsBackend {
    config: GsvConfig,
}

// Reloading the configuration can replace a router while a previous inference
// is still running. Keep a single worker budget across those generations.
static GSV_WORKER: Mutex<()> = Mutex::new(());

fn reserve_worker(lock: &Mutex<()>, deadline: Instant) -> Result<MutexGuard<'_, ()>, String> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("GPT-SoVITS 排队超时".into());
        }
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(left.min(Duration::from_millis(20)))
            }
        }
    }
}

fn cli_lang(label: &str) -> &'static str {
    match label {
        "日文" => "ja",
        "英文" => "en",
        _ => "zh",
    }
}

impl GptSovitsBackend {
    pub fn new(config: GsvConfig) -> Self {
        Self { config }
    }

    pub fn synthesize(&self, text: &str, voice_language: &str) -> Result<GsvAudioOutput, String> {
        self.synthesize_with_mood(text, voice_language, "neutral")
    }

    pub fn synthesize_with_mood(
        &self,
        text: &str,
        voice_language: &str,
        mood: &str,
    ) -> Result<GsvAudioOutput, String> {
        let cfg = &self.config;
        let deadline = Instant::now() + Duration::from_secs(cfg.timeout_seconds.clamp(1, 600));
        let _guard = reserve_worker(&GSV_WORKER, deadline)?;
        let status = probe_gsv(cfg);
        if !matches!(status, GsvStatus::Configured { .. }) {
            return Err(format!("GPT-SoVITS 未就绪 {status:?}"));
        }
        let worker = worker_path().ok_or("无法定位 GPT-SoVITS 原生程序")?;
        let model = cfg
            .gsv_root
            .as_ref()
            .ok_or("缺少模型目录")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let (ref_audio, ref_text, label) =
            reference_for_mood(cfg, voice_language, mood).ok_or("缺少参考音频")?;
        if ref_text.trim().is_empty() {
            return Err("缺少参考音频对应文本".into());
        }
        if (label == "日文" || gsv_language_label(voice_language) == "日文")
            && !model.join("g2p_ja/metadata.json").is_file()
        {
            return Err("GPT-SoVITS 日语需要模型目录下的 g2p_ja 发音词典".into());
        }
        let ref_audio = fs::canonicalize(ref_audio).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("mea-gsv-{}-{stamp}", std::process::id()));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|e| e.to_string())?;
        let scratch = Scratch(dir);
        let wav = scratch.0.join("speech.wav");
        let started = Instant::now();
        let mut cmd = Command::new(&worker);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let bin = worker.parent().ok_or("无法定位语音运行库")?;
        #[cfg(windows)]
        cmd.env("ORT_DYLIB_PATH", bin.join("onnxruntime.dll"));
        let mut child = cmd
            .current_dir(bin)
            .arg("--model-path")
            .arg(model)
            .arg("--ref-audio")
            .arg(ref_audio)
            .arg(format!("--ref-text={ref_text}"))
            .arg("--ref-lang")
            .arg(cli_lang(label))
            .arg(format!("--text={text}"))
            .arg("--lang")
            .arg(cli_lang(gsv_language_label(voice_language)))
            .arg("--seed")
            .arg(GSV_INFER_SEED.to_string())
            .arg("--top-k")
            .arg(cfg.top_k.to_string())
            .arg("--top-p")
            .arg(cfg.top_p.to_string())
            .arg("--temperature")
            .arg(cfg.temperature.to_string())
            .arg("--output")
            .arg(&wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动原生 GPT-SoVITS 失败 {e}"))?;
        loop {
            match child.try_wait() {
                Ok(Some(exit)) if exit.success() => break,
                Ok(Some(exit)) => return Err(format!("GPT-SoVITS 推理失败 {exit}")),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("GPT-SoVITS 超时或进程异常".into());
                }
            }
        }
        let wav_bytes = fs::read(&wav).map_err(|e| format!("读取语音失败 {e}"))?;
        let info = parse_wav_info(&wav_bytes).map_err(|e| e.to_string())?;
        if info.duration_ms == 0 {
            return Err("语音为空".into());
        }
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
    fn waiting_for_inference_consumes_the_timeout() {
        let lock = Mutex::new(());
        let first = lock.lock().unwrap();
        let deadline = Instant::now() + Duration::from_millis(10);
        assert!(reserve_worker(&lock, deadline).is_err());
        drop(first);
        assert!(reserve_worker(&lock, deadline).is_err());
        assert!(reserve_worker(&lock, Instant::now() + Duration::from_secs(1)).is_ok());
    }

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
        fs::write(dir.join("zh_neutral.wav"), b"RIFF").unwrap();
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

        fs::write(dir.join("jp_soft.wav"), b"RIFF").unwrap();
        fs::write(dir.join("jp_soft.txt"), "静かに。").unwrap();
        let mut cfg = GsvConfig {
            reference_audios: map,
            ..Default::default()
        };
        assert_eq!(reference_for_mood(&cfg, "ja", "shy").unwrap().0, p_ja);
        cfg.bundled_reference_dir = Some(dir.clone());
        assert_eq!(reference_for_mood(&cfg, "ja", "shy").unwrap().1, "静かに。");
        assert_eq!(reference_for_mood(&cfg, "ja", "angry").unwrap().0, p_ja);
        let _ = fs::remove_dir_all(&dir);
    }
}
