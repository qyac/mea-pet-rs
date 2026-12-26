//! External persistent `vits_infer.py --serve` subprocess client over stdin/stdout NDJSON.
//!
//! Strictly follows `HANDOFF.md` §2.3: never rewrite PyTorch or multilingual G2P in Rust.
//! Matches the exact wire protocol of legacy `mea-pet-public` (`meapet/tools/vits_infer.py`):
//! - Ready banner on stdout: `{"event":"ready","model":"..."}` (skips stray non-JSON lines)
//! - Request line on stdin:  `{"id":"...","text":"...","output":"...","speaker":"...","noise_scale":...,"noise_scale_w":...,"length_scale":...}`
//! - Response line on stdout: `{"id":"...","ok":true,"output":"..."}` or `{"id":"...","ok":false,"error":"..."}`
//! - Guaranteed child process termination on `Drop` (zero orphan Python processes).

use std::error::Error;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Configuration for spawning a persistent `vits_infer.py --serve` subprocess.
#[derive(Clone, Debug)]
pub struct VitsSubprocessConfig {
    pub python_exe: PathBuf,
    pub script_path: PathBuf,
    pub model_path: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub default_speaker: String,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
}

impl VitsSubprocessConfig {
    pub fn new(python_exe: impl Into<PathBuf>, script_path: impl Into<PathBuf>) -> Self {
        Self {
            python_exe: python_exe.into(),
            script_path: script_path.into(),
            model_path: None,
            config_path: None,
            default_speaker: "Mea".to_string(),
            startup_timeout: Duration::from_secs(120),
            request_timeout: Duration::from_secs(120),
        }
    }
}

/// Honest diagnostic status for the external `vits_infer.py --serve` backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VitsStatus {
    PathsChecked,
    Ready {
        python_exe: String,
        script_path: String,
        model_path: Option<String>,
    },
    MissingPython {
        path: String,
    },
    MissingScript {
        path: String,
    },
    MissingModel {
        path: String,
    },
    StartupFailed {
        reason: String,
    },
    SynthesisFailed {
        reason: String,
    },
}

/// Errors returned by [`VitsServeClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VitsError {
    MissingPython(String),
    MissingScript(String),
    MissingModel(String),
    StartupTimeout(Duration),
    ProcessExitedEarly(String),
    RequestTimeout(Duration),
    RemoteError(String),
    Io(String),
}

impl VitsError {
    pub fn to_status(&self) -> VitsStatus {
        match self {
            VitsError::MissingPython(path) => VitsStatus::MissingPython { path: path.clone() },
            VitsError::MissingScript(path) => VitsStatus::MissingScript { path: path.clone() },
            VitsError::MissingModel(path) => VitsStatus::MissingModel { path: path.clone() },
            VitsError::StartupTimeout(d) => VitsStatus::StartupFailed {
                reason: format!("startup timed out after {:.1}s", d.as_secs_f64()),
            },
            VitsError::ProcessExitedEarly(msg) => VitsStatus::StartupFailed {
                reason: msg.clone(),
            },
            VitsError::RequestTimeout(d) => VitsStatus::SynthesisFailed {
                reason: format!("request timed out after {:.1}s", d.as_secs_f64()),
            },
            VitsError::RemoteError(msg) | VitsError::Io(msg) => VitsStatus::SynthesisFailed {
                reason: msg.clone(),
            },
        }
    }
}

impl fmt::Display for VitsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VitsError::MissingPython(p) => write!(f, "VITS Python interpreter not found: {p}"),
            VitsError::MissingScript(p) => write!(f, "vits_infer.py script not found: {p}"),
            VitsError::MissingModel(p) => write!(f, "VITS model/config file not found: {p}"),
            VitsError::StartupTimeout(d) => {
                write!(f, "vits_infer.py --serve ready timeout after {:.1}s", d.as_secs_f64())
            }
            VitsError::ProcessExitedEarly(msg) => {
                write!(f, "vits_infer.py --serve exited unexpectedly: {msg}")
            }
            VitsError::RequestTimeout(d) => {
                write!(f, "vits_infer.py --serve request timeout after {:.1}s", d.as_secs_f64())
            }
            VitsError::RemoteError(msg) => write!(f, "vits_infer.py --serve error: {msg}"),
            VitsError::Io(msg) => write!(f, "VITS subprocess I/O error: {msg}"),
        }
    }
}

impl Error for VitsError {}

/// Single synthesis request parameters matching `vits_infer.py --serve`.
#[derive(Clone, Debug, Serialize)]
pub struct VitsSynthesisParams {
    pub speaker: Option<String>,
    pub noise_scale: f32,
    pub noise_scale_w: f32,
    pub length_scale: f32,
}

impl Default for VitsSynthesisParams {
    fn default() -> Self {
        Self {
            speaker: None,
            noise_scale: 0.667,
            noise_scale_w: 0.6,
            length_scale: 1.0,
        }
    }
}

/// Output of a single `vits_infer.py --serve` synthesis request.
#[derive(Clone, Debug)]
pub struct VitsSynthResult {
    pub output_wav: PathBuf,
    pub wav_bytes: Vec<u8>,
    pub sample_rate: u32,
    pub num_samples: usize,
    pub duration_ms: u64,
    pub synthesis_ms: u64,
}

#[derive(Serialize)]
struct WireRequest<'a> {
    id: String,
    text: &'a str,
    output: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker: Option<&'a str>,
    noise_scale: f32,
    noise_scale_w: f32,
    length_scale: f32,
}

struct RunningWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    lines_rx: mpsc::Receiver<Option<String>>,
    reader_join: Option<JoinHandle<()>>,
    ready_model: Option<String>,
}

impl RunningWorker {
    fn shutdown(mut self) {
        // Close stdin so Python's `for line in sys.stdin:` exits cleanly.
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut exited = false;
        while Instant::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(jh) = self.reader_join.take() {
            let _ = jh.join();
        }
    }
}

/// Persistent warm `vits_infer.py --serve` subprocess manager.
pub struct VitsServeClient {
    config: VitsSubprocessConfig,
    worker: Option<RunningWorker>,
    next_id: AtomicU64,
    startup_ms: Option<u64>,
}

impl VitsServeClient {
    /// Validates paths and prepares a lazy/warm [`VitsServeClient`].
    pub fn new(config: VitsSubprocessConfig) -> Self {
        Self {
            config,
            worker: None,
            next_id: AtomicU64::new(1),
            startup_ms: None,
        }
    }

    /// Probes whether the configured Python interpreter, script, and model files exist on disk.
    pub fn probe_paths(config: &VitsSubprocessConfig) -> VitsStatus {
        if config.python_exe.components().count() > 1 && !config.python_exe.is_file() {
            return VitsStatus::MissingPython {
                path: config.python_exe.display().to_string(),
            };
        }
        if !config.script_path.is_file() {
            return VitsStatus::MissingScript {
                path: config.script_path.display().to_string(),
            };
        }
        if let Some(ref m) = config.model_path {
            if !m.is_file() {
                return VitsStatus::MissingModel {
                    path: m.display().to_string(),
                };
            }
        }
        if let Some(ref c) = config.config_path {
            if !c.is_file() {
                return VitsStatus::MissingModel {
                    path: c.display().to_string(),
                };
            }
        }
        VitsStatus::PathsChecked
    }

    /// Wait for the worker's ready event. Does not request synthesis or play audio.
    pub fn probe(config: VitsSubprocessConfig) -> VitsStatus {
        let mut client = Self::new(config);
        match client.ensure_started() {
            Ok(_) => VitsStatus::Ready {
                python_exe: client.config.python_exe.display().to_string(),
                script_path: client.config.script_path.display().to_string(),
                model_path: client.ready_model().map(str::to_owned),
            },
            Err(err) => err.to_status(),
        }
    }

    /// Starts the persistent `vits_infer.py --serve` subprocess if not already running and waits
    /// for its `{"event":"ready",...}` banner on stdout.
    pub fn ensure_started(&mut self) -> Result<u64, VitsError> {
        if let Some(ref mut w) = self.worker {
            if w.child.try_wait().ok().flatten().is_none() {
                return Ok(self.startup_ms.unwrap_or(0));
            }
            if let Some(dead) = self.worker.take() {
                dead.shutdown();
            }
        }

        match Self::probe_paths(&self.config) {
            VitsStatus::MissingPython { path } => return Err(VitsError::MissingPython(path)),
            VitsStatus::MissingScript { path } => return Err(VitsError::MissingScript(path)),
            VitsStatus::MissingModel { path } => return Err(VitsError::MissingModel(path)),
            _ => {}
        }

        let start = Instant::now();
        let mut cmd = Command::new(&self.config.python_exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.arg(&self.config.script_path).arg("--serve");
        if let Some(ref model) = self.config.model_path {
            cmd.arg("--model").arg(model);
        }
        if let Some(ref cfg) = self.config.config_path {
            cmd.arg("--config").arg(cfg);
        }
        if !self.config.default_speaker.is_empty() {
            cmd.arg("--speaker").arg(&self.config.default_speaker);
        }
        cmd.env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VitsError::MissingPython(self.config.python_exe.display().to_string())
            } else {
                VitsError::ProcessExitedEarly(format!("failed to spawn Python: {e}"))
            }
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| VitsError::Io("failed to capture subprocess stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| VitsError::Io("failed to capture subprocess stdout".to_string()))?;

        let (lines_tx, lines_rx) = mpsc::channel::<Option<String>>();
        let reader_join = thread::Builder::new()
            .name("meapet-vits-stdout".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            let _ = lines_tx.send(None);
                            break;
                        }
                        Ok(_) => {
                            if lines_tx.send(Some(line.clone())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| VitsError::Io(format!("spawn stdout reader failed: {e}")))?;

        let mut worker = RunningWorker {
            child,
            stdin: Some(stdin),
            lines_rx,
            reader_join: Some(reader_join),
            ready_model: None,
        };

        let deadline = Instant::now() + self.config.startup_timeout;
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                worker.shutdown();
                return Err(VitsError::StartupTimeout(self.config.startup_timeout));
            };
            match worker.lines_rx.recv_timeout(remaining) {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        // Skip non-JSON stray lines emitted by third-party imports.
                        continue;
                    };
                    if val.get("event").and_then(Value::as_str) == Some("ready") {
                        worker.ready_model =
                            val.get("model").and_then(Value::as_str).map(str::to_string);
                        break;
                    }
                }
                Ok(None) => {
                    let status = worker.child.try_wait().ok().flatten();
                    worker.shutdown();
                    return Err(VitsError::ProcessExitedEarly(format!(
                        "stdout EOF before ready banner (exit={status:?})"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    worker.shutdown();
                    return Err(VitsError::StartupTimeout(self.config.startup_timeout));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    worker.shutdown();
                    return Err(VitsError::ProcessExitedEarly(
                        "stdout reader disconnected before ready banner".to_string(),
                    ));
                }
            }
        }

        let elapsed = start.elapsed().as_millis() as u64;
        self.startup_ms = Some(elapsed);
        self.worker = Some(worker);
        Ok(elapsed)
    }

    /// Returns the OS PID of the currently running persistent worker, if alive.
    pub fn worker_pid(&self) -> Option<u32> {
        self.worker.as_ref().map(|w| w.child.id())
    }

    /// Returns the model path reported in the `{"event":"ready","model":...}` banner.
    pub fn ready_model(&self) -> Option<&str> {
        self.worker.as_ref()?.ready_model.as_deref()
    }

    /// Synthesizes `text` into `output_wav` using the persistent warm worker.
    ///
    /// If the pipe is broken, automatically kills the dead worker so the next call restarts cleanly.
    pub fn synthesize_to_wav(
        &mut self,
        text: &str,
        output_wav: impl AsRef<Path>,
        params: &VitsSynthesisParams,
    ) -> Result<VitsSynthResult, VitsError> {
        self.ensure_started()?;
        let out_path = output_wav.as_ref();
        let out_str = out_path.to_str().ok_or_else(|| {
            VitsError::Io(format!("output path '{}' is not valid UTF-8", out_path.display()))
        })?;

        let req_id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let req = WireRequest {
            id: req_id.clone(),
            text,
            output: out_str,
            speaker: params.speaker.as_deref(),
            noise_scale: params.noise_scale,
            noise_scale_w: params.noise_scale_w,
            length_scale: params.length_scale,
        };
        let mut line = serde_json::to_string(&req)
            .map_err(|e| VitsError::Io(format!("serialize VITS request failed: {e}")))?;
        line.push('\n');

        let synth_start = Instant::now();
        {
            let worker = self
                .worker
                .as_mut()
                .ok_or_else(|| VitsError::Io("worker not running".to_string()))?;
            let stdin = worker
                .stdin
                .as_mut()
                .ok_or_else(|| VitsError::Io("worker stdin closed".to_string()))?;
            if let Err(err) = stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()) {
                if let Some(dead) = self.worker.take() {
                    dead.shutdown();
                }
                return Err(VitsError::Io(format!("write to VITS stdin failed: {err}")));
            }
        }

        let deadline = Instant::now() + self.config.request_timeout;
        let response_val = loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                if let Some(hung) = self.worker.take() {
                    hung.shutdown();
                }
                return Err(VitsError::RequestTimeout(self.config.request_timeout));
            };
            let worker = self.worker.as_ref().unwrap();
            match worker.lines_rx.recv_timeout(remaining) {
                Ok(Some(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    let resp_id = match val.get("id") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Number(n)) => n.to_string(),
                        _ => continue,
                    };
                    if resp_id == req_id {
                        break val;
                    }
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(dead) = self.worker.take() {
                        dead.shutdown();
                    }
                    return Err(VitsError::ProcessExitedEarly(
                        "VITS worker exited mid-request".to_string(),
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(hung) = self.worker.take() {
                        hung.shutdown();
                    }
                    return Err(VitsError::RequestTimeout(self.config.request_timeout));
                }
            }
        };

        let synthesis_ms = synth_start.elapsed().as_millis() as u64;
        let ok = response_val
            .get("ok")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !ok {
            // The external engine may echo prompts and paths in its error text.
            return Err(VitsError::RemoteError("worker rejected synthesis".into()));
        }

        let wav_bytes = std::fs::read(out_path).map_err(|e| {
            VitsError::Io(format!(
                "VITS reported ok but WAV '{}' unreadable: {e}",
                out_path.display()
            ))
        })?;
        let info = meapet_audio::parse_wav_info(&wav_bytes)
            .map_err(|e| VitsError::Io(format!("invalid WAV emitted by VITS: {e}")))?;

        Ok(VitsSynthResult {
            output_wav: out_path.to_path_buf(),
            wav_bytes,
            sample_rate: info.sample_rate,
            num_samples: info.num_samples,
            duration_ms: info.duration_ms,
            synthesis_ms,
        })
    }

    /// Cancels/kills any running worker process immediately so subsequent calls start fresh.
    pub fn cancel_and_stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.shutdown();
        }
    }
}

impl Drop for VitsServeClient {
    fn drop(&mut self) {
        self.cancel_and_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const MOCK_VITS_SERVE_PY: &str = r#"
import json, math, os, struct, sys, time, wave

# Emit a stray non-JSON line before ready to test protocol resilience
print("Loaded checkpoint mock_model.pth", flush=True)
print(json.dumps({"event": "ready", "model": "mock.pth"}), flush=True)

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    text = req.get("text", "")
    out = req.get("output", "")
    if text == "TRIGGER_ERROR":
        print(json.dumps({"id": rid, "ok": False, "error": "mock synthesis error"}), flush=True)
        continue
    if text == "TRIGGER_SLOW":
        time.sleep(2.0)
    os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
    sr = 24000
    n = int(sr * 0.25)
    with wave.open(out, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sr)
        frames = bytearray()
        for i in range(n):
            v = int(8000 * math.sin(2.0 * math.pi * 440.0 * i / sr))
            frames.extend(struct.pack("<h", v))
        wf.writeframes(bytes(frames))
    print(json.dumps({"id": rid, "ok": True, "output": out}), flush=True)
"#;

    #[test]
    fn mock_vits_serve_multi_turn_warm_reuse_error_timeout_and_clean_drop() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("meapet_vits_mock_{stamp}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let script_path = tmp_dir.join("mock_vits_infer.py");
        std::fs::write(&script_path, MOCK_VITS_SERVE_PY).unwrap();

        let python_exe = if cfg!(target_os = "windows") {
            "python"
        } else {
            "python3"
        };
        let mut cfg = VitsSubprocessConfig::new(python_exe, &script_path);
        cfg.startup_timeout = Duration::from_secs(10);
        cfg.request_timeout = Duration::from_millis(600);

        let mut client = VitsServeClient::new(cfg);
        client.ensure_started().expect("mock vits ready");
        let pid1 = client.worker_pid().expect("worker pid");
        assert_eq!(client.ready_model(), Some("mock.pth"));

        // Turn 1: Chinese UTF-8 synthesis
        let wav1 = tmp_dir.join("turn1.wav");
        let res1 = client
            .synthesize_to_wav("[ZH]你好梅尔[ZH]", &wav1, &VitsSynthesisParams::default())
            .expect("turn 1 synth");
        assert_eq!(res1.duration_ms, 250);
        assert!(res1.wav_bytes.len() > 44);

        // Turn 2: reuses the SAME warm PID
        let wav2 = tmp_dir.join("turn2.wav");
        let res2 = client
            .synthesize_to_wav("[JA]こんにちは[JA]", &wav2, &VitsSynthesisParams::default())
            .expect("turn 2 synth");
        assert_eq!(res2.duration_ms, 250);
        assert_eq!(client.worker_pid(), Some(pid1));

        // Turn 3: remote error does NOT kill warm worker
        let wav3 = tmp_dir.join("turn3.wav");
        let err = client
            .synthesize_to_wav("TRIGGER_ERROR", &wav3, &VitsSynthesisParams::default())
            .unwrap_err();
        assert!(matches!(err, VitsError::RemoteError(_)));
        assert_eq!(client.worker_pid(), Some(pid1));

        // Turn 4: timeout kills hung worker and next request restarts cleanly
        let wav4 = tmp_dir.join("turn4.wav");
        let timeout_err = client
            .synthesize_to_wav("TRIGGER_SLOW", &wav4, &VitsSynthesisParams::default())
            .unwrap_err();
        assert!(matches!(timeout_err, VitsError::RequestTimeout(_)));
        assert_eq!(client.worker_pid(), None);

        let wav5 = tmp_dir.join("turn5.wav");
        let res5 = client
            .synthesize_to_wav("[ZH]重启恢复[ZH]", &wav5, &VitsSynthesisParams::default())
            .expect("post-timeout recovery");
        assert_eq!(res5.duration_ms, 250);
        assert!(client.worker_pid().is_some());

        drop(client);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn probe_checks_ready_banner_instead_of_just_files() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let script = std::env::temp_dir().join(format!("meapet_vits_no_ready_{ts}.py"));
        std::fs::write(&script, "raise SystemExit(3)").unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let status = VitsServeClient::probe(VitsSubprocessConfig::new(python, &script));
        let _ = std::fs::remove_file(&script);
        assert!(matches!(status, VitsStatus::StartupFailed { .. }));
    }

    #[test]
    fn measures_float_wav_and_reports_warm_turn_failure() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("meapet_vits_float_{ts}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let script = tmp_dir.join("float_warm.py");
        std::fs::write(
            &script,
            r#"
import json, struct, sys
print('{"event":"ready"}', flush=True)
for i, line in enumerate(sys.stdin):
    r = json.loads(line)
    if i:
        print(json.dumps(dict(id=r['id'], ok=False, error='remote failure')), flush=True)
        continue
    data = bytes(1600 * 4)
    fmt = struct.pack('<HHIIHHH', 3, 1, 16000, 64000, 4, 32, 0)
    payload = b'WAVEfmt ' + struct.pack('<I', len(fmt)) + fmt + b'fact' + struct.pack('<II', 4, 1600) + b'data' + struct.pack('<I', len(data)) + data
    with open(r['output'], 'wb') as f:
        f.write(b'RIFF' + struct.pack('<I', len(payload)) + payload)
    print(json.dumps(dict(id=r['id'], ok=True, output=r['output'])), flush=True)
"#,
        )
        .unwrap();

        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut client = VitsServeClient::new(VitsSubprocessConfig::new(python, &script));
        let wav1 = tmp_dir.join("turn1.wav");
        let res1 = client
            .synthesize_to_wav("hello", &wav1, &VitsSynthesisParams::default())
            .expect("turn 1 float wav");
        assert_eq!(res1.sample_rate, 16000);
        assert_eq!(res1.num_samples, 1600);
        assert_eq!(res1.duration_ms, 100);

        let wav2 = tmp_dir.join("turn2.wav");
        let err = client
            .synthesize_to_wav("second", &wav2, &VitsSynthesisParams::default())
            .unwrap_err();
        assert!(matches!(err.to_status(), VitsStatus::SynthesisFailed { .. }));

        drop(client);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
