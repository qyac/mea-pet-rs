//! Phase 0 Gate 4 joint smoke & diagnostics binary: `meapet-tts` + `meapet-audio` (`rodio`).
//!
//! Supports:
//! - `--doctor` (honest JSON diagnostics for audio, sherpa-onnx C API, and vits_infer.py --serve)
//! - Live `sherpa-onnx` offline ONNX synthesis -> `rodio` playback + 0–100% real-time volume sweep + echo gating
//! - Live persistent `vits_infer.py --serve` warm multi-turn synthesis -> `rodio` playback
//! - `--smoke-test` (runs full honest Gate 4 report)

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use meapet_audio::{
    bubble_duration_ms, generate_sine_wav, probe_audio_output, AudioDiagnostics, AudioPlayer,
};
use meapet_tts::sherpa::{
    default_library_candidates, probe_sherpa, SherpaModelConfig, SherpaStatus, SherpaTtsEngine,
};
use meapet_tts::vits_subprocess::{
    VitsServeClient, VitsStatus, VitsSubprocessConfig, VitsSynthesisParams,
};
use meapet_tts::SynthesisMetrics;
use serde::Serialize;

#[derive(Serialize)]
struct VolumeStepRecord {
    target_percent: u8,
    actual_percent: u8,
    is_playing: bool,
    is_echo_gated: bool,
}

#[derive(Serialize)]
struct AudioPlaybackReport {
    device_name: String,
    source_label: String,
    duration_ms: u64,
    bubble_duration_ms: u64,
    volume_steps: Vec<VolumeStepRecord>,
    echo_gated_during_playback: bool,
    echo_gated_during_hangover: bool,
    echo_gated_after_hangover: bool,
    stop_interrupt_latency_ms: f64,
    playing_after_stop: bool,
    gated_after_stop: bool,
}

#[derive(Serialize)]
struct SherpaRunReport {
    status: SherpaStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    synthesis: Option<SynthesisMetrics>,
}

#[derive(Serialize)]
struct VitsRunReport {
    status: VitsStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    startup_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker_pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn1_cold_or_first: Option<SynthesisMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn2_warm: Option<SynthesisMetrics>,
}

#[derive(Serialize)]
struct Gate4Report {
    audio_diagnostics: AudioDiagnostics,
    sherpa: SherpaRunReport,
    vits: VitsRunReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    playback: Option<AudioPlaybackReport>,
}

struct Cli {
    doctor_only: bool,
    sherpa_lib: Option<PathBuf>,
    sherpa_model: Option<PathBuf>,
    sherpa_text: String,
    sherpa_sid: i32,
    vits_python: Option<PathBuf>,
    vits_script: Option<PathBuf>,
    vits_model: Option<PathBuf>,
    vits_config: Option<PathBuf>,
    vits_text: String,
    vits_speaker: String,
    volume_sweep: bool,
}

fn print_usage() {
    eprintln!(
        "gate4_tts_poc — Phase 0 Gate 4 sherpa-onnx + vits_infer.py --serve + rodio PoC\n\
         \n\
         OPTIONS:\n\
           --doctor                 Print honest JSON diagnostics only (no synthesis/playback)\n\
           --sherpa-lib <PATH>      Path to sherpa-onnx-c-api.dll / libsherpa-onnx-c-api.so\n\
           --sherpa-model <DIR>     Path to offline ONNX VITS model directory\n\
           --sherpa-text <TEXT>     Text to synthesize via sherpa-onnx\n\
           --sherpa-sid <INT>       Speaker ID for sherpa-onnx (default: 0)\n\
           --vits-python <PATH>     Python interpreter for vits_infer.py --serve\n\
           --vits-script <PATH>     Path to vits_infer.py\n\
           --vits-model <PATH>      Optional --model G_latest.pth override\n\
           --vits-config <PATH>     Optional --config finetune_speaker.json override\n\
           --vits-text <TEXT>       Text to synthesize via vits_infer.py --serve\n\
           --vits-speaker <NAME>    Speaker name for VITS (default: Mea)\n\
           --volume-sweep           Play synthesized audio (or fallback sine) with 0-100% live volume sweep & echo-gate check\n\
           --smoke-test             Enable --volume-sweep and run full configured checks\n\
           -h, --help               Show this help"
    );
}

fn parse_cli() -> Result<Option<Cli>, String> {
    let mut args = std::env::args().skip(1);
    let mut cli = Cli {
        doctor_only: false,
        sherpa_lib: None,
        sherpa_model: None,
        sherpa_text: "你好，我是梅尔，离线语音合成测试成功。".to_string(),
        sherpa_sid: 0,
        vits_python: None,
        vits_script: None,
        vits_model: None,
        vits_config: None,
        vits_text: "[ZH]你好，梅尔的外部语音子进程测试成功。[ZH]".to_string(),
        vits_speaker: "Mea".to_string(),
        volume_sweep: false,
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--doctor" => cli.doctor_only = true,
            "--sherpa-lib" => {
                cli.sherpa_lib = Some(PathBuf::from(
                    args.next().ok_or("--sherpa-lib requires a path")?,
                ));
            }
            "--sherpa-model" => {
                cli.sherpa_model = Some(PathBuf::from(
                    args.next().ok_or("--sherpa-model requires a directory")?,
                ));
            }
            "--sherpa-text" => {
                cli.sherpa_text = args.next().ok_or("--sherpa-text requires text")?;
            }
            "--sherpa-sid" => {
                let raw = args.next().ok_or("--sherpa-sid requires an integer")?;
                cli.sherpa_sid = raw.parse().map_err(|_| format!("invalid --sherpa-sid '{raw}'"))?;
            }
            "--vits-python" => {
                cli.vits_python = Some(PathBuf::from(
                    args.next().ok_or("--vits-python requires a path")?,
                ));
            }
            "--vits-script" => {
                cli.vits_script = Some(PathBuf::from(
                    args.next().ok_or("--vits-script requires a path")?,
                ));
            }
            "--vits-model" => {
                cli.vits_model = Some(PathBuf::from(
                    args.next().ok_or("--vits-model requires a path")?,
                ));
            }
            "--vits-config" => {
                cli.vits_config = Some(PathBuf::from(
                    args.next().ok_or("--vits-config requires a path")?,
                ));
            }
            "--vits-text" => {
                cli.vits_text = args.next().ok_or("--vits-text requires text")?;
            }
            "--vits-speaker" => {
                cli.vits_speaker = args.next().ok_or("--vits-speaker requires a speaker name")?;
            }
            "--volume-sweep" | "--smoke-test" => cli.volume_sweep = true,
            other => return Err(format!("unknown argument '{other}' (use --help)")),
        }
    }
    Ok(Some(cli))
}

fn run_playback_sweep(
    source_label: &str,
    wav_bytes: Vec<u8>,
) -> Result<AudioPlaybackReport, String> {
    let player = AudioPlayer::with_hangover_ms(150).map_err(|e| e.to_string())?;
    player.set_volume_percent(0);

    let duration_ms = player.play_wav_bytes(wav_bytes).map_err(|e| e.to_string())?;
    let bubble_ms = bubble_duration_ms(duration_ms, 2000);

    let step_targets = [0u8, 25, 60, 100, 10];
    let step_sleep_ms = (duration_ms / 8).clamp(35, 110);
    let mut volume_steps = Vec::with_capacity(step_targets.len());

    for &pct in &step_targets {
        player.set_volume_percent(pct);
        thread::sleep(Duration::from_millis(step_sleep_ms));
        volume_steps.push(VolumeStepRecord {
            target_percent: pct,
            actual_percent: player.volume_percent(),
            is_playing: player.is_playing(),
            is_echo_gated: player.is_echo_gated(),
        });
    }

    let echo_gated_during_playback = volume_steps.iter().any(|s| s.is_playing && s.is_echo_gated);

    // Wait for clip to finish naturally so we observe the 150ms echo hangover transition.
    let wait_deadline = Instant::now() + Duration::from_millis(duration_ms.saturating_add(1500));
    while player.is_playing() && Instant::now() < wait_deadline {
        thread::sleep(Duration::from_millis(15));
    }
    thread::sleep(Duration::from_millis(30));
    let echo_gated_during_hangover = player.is_echo_gated();
    thread::sleep(Duration::from_millis(190));
    let echo_gated_after_hangover = player.is_echo_gated();

    // Verify immediate stop() interruption latency on a 1200ms gentle clip.
    player.set_volume_percent(5);
    let interrupt_wav = generate_sine_wav(330.0, 1200, 24_000, 0.05);
    let _ = player.play_wav_bytes(interrupt_wav);
    thread::sleep(Duration::from_millis(60));
    let stop_start = Instant::now();
    player.stop();
    let stop_interrupt_latency_ms =
        (stop_start.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;

    Ok(AudioPlaybackReport {
        device_name: player.device_name().to_string(),
        source_label: source_label.to_string(),
        duration_ms,
        bubble_duration_ms: bubble_ms,
        volume_steps,
        echo_gated_during_playback,
        echo_gated_during_hangover,
        echo_gated_after_hangover,
        stop_interrupt_latency_ms,
        playing_after_stop: player.is_playing(),
        gated_after_stop: player.is_echo_gated(),
    })
}

fn main() -> ExitCode {
    let cli = match parse_cli() {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("[gate4_tts_poc] {msg}");
            print_usage();
            return ExitCode::from(2);
        }
    };

    let audio_diagnostics = probe_audio_output();
    let lib_candidates = default_library_candidates(cli.sherpa_lib.as_deref());

    if cli.doctor_only {
        let sherpa_status = probe_sherpa(&lib_candidates, cli.sherpa_model.as_deref());
        let vits_status = match (&cli.vits_python, &cli.vits_script) {
            (Some(py), Some(script)) => {
                let mut cfg = VitsSubprocessConfig::new(py, script);
                cfg.model_path = cli.vits_model.clone();
                cfg.config_path = cli.vits_config.clone();
                VitsServeClient::probe_paths(&cfg)
            }
            (None, _) => VitsStatus::MissingPython {
                path: "(no --vits-python provided)".to_string(),
            },
            (_, None) => VitsStatus::MissingScript {
                path: "(no --vits-script provided)".to_string(),
            },
        };
        let report = Gate4Report {
            audio_diagnostics,
            sherpa: SherpaRunReport {
                status: sherpa_status,
                synthesis: None,
            },
            vits: VitsRunReport {
                status: vits_status,
                startup_ms: None,
                worker_pid: None,
                turn1_cold_or_first: None,
                turn2_warm: None,
            },
            playback: None,
        };
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return ExitCode::SUCCESS;
    }

    let mut playback_wav: Option<(String, Vec<u8>)> = None;

    // 1. sherpa-onnx C API offline synthesis
    let sherpa_report = match cli.sherpa_model.as_deref() {
        Some(model_dir) => match SherpaModelConfig::from_vits_dir(model_dir)
            .and_then(|cfg| SherpaTtsEngine::load(&lib_candidates, &cfg))
        {
            Ok(engine) => {
                let status = engine.status();
                match engine.synthesize(&cli.sherpa_text, cli.sherpa_sid, 1.0) {
                    Ok(audio) => {
                        let rtf = if audio.duration_ms > 0 {
                            ((audio.synthesis_ms as f64) / (audio.duration_ms as f64) * 1000.0)
                                .round()
                                / 1000.0
                        } else {
                            0.0
                        };
                        let metrics = SynthesisMetrics {
                            sample_rate: audio.sample_rate,
                            num_samples: audio.samples.len(),
                            duration_ms: audio.duration_ms,
                            synthesis_ms: audio.synthesis_ms,
                            rtf,
                        };
                        playback_wav = Some(("sherpa-onnx".to_string(), audio.to_wav_bytes()));
                        SherpaRunReport {
                            status,
                            synthesis: Some(metrics),
                        }
                    }
                    Err(err) => SherpaRunReport {
                        status: err.to_status(),
                        synthesis: None,
                    },
                }
            }
            Err(err) => SherpaRunReport {
                status: err.to_status(),
                synthesis: None,
            },
        },
        None => SherpaRunReport {
            status: probe_sherpa(&lib_candidates, None),
            synthesis: None,
        },
    };

    // 2. External persistent vits_infer.py --serve synthesis (2 turns: first + warm reuse)
    let vits_report = match (&cli.vits_python, &cli.vits_script) {
        (Some(py), Some(script)) => {
            let mut cfg = VitsSubprocessConfig::new(py, script);
            cfg.model_path = cli.vits_model.clone();
            cfg.config_path = cli.vits_config.clone();
            cfg.default_speaker = cli.vits_speaker.clone();

            let mut client = VitsServeClient::new(cfg);
            match client.ensure_started() {
                Ok(startup_ms) => {
                    let worker_pid = client.worker_pid();
                    let ready_model = client.ready_model().map(str::to_string);
                    let stamp = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos();
                    let out1 = std::env::temp_dir().join(format!("meapet_vits_t1_{stamp}.wav"));
                    let out2 = std::env::temp_dir().join(format!("meapet_vits_t2_{stamp}.wav"));
                    let params = VitsSynthesisParams {
                        speaker: Some(cli.vits_speaker.clone()),
                        ..VitsSynthesisParams::default()
                    };

                    let t1 = client.synthesize_to_wav(&cli.vits_text, &out1, &params);
                    let t2 = if t1.is_ok() {
                        Some(client.synthesize_to_wav(&cli.vits_text, &out2, &params))
                    } else {
                        None
                    };

                    let report = match t1 {
                        Ok(r1) => {
                            let m1 = SynthesisMetrics {
                                sample_rate: 22_050,
                                num_samples: r1.wav_bytes.len().saturating_sub(44) / 2,
                                duration_ms: r1.duration_ms,
                                synthesis_ms: r1.synthesis_ms,
                                rtf: if r1.duration_ms > 0 {
                                    ((r1.synthesis_ms as f64) / (r1.duration_ms as f64) * 1000.0)
                                        .round()
                                        / 1000.0
                                } else {
                                    0.0
                                },
                            };
                            if playback_wav.is_none() {
                                playback_wav = Some(("vits_subprocess".to_string(), r1.wav_bytes));
                            }
                            let m2 = match t2 {
                                Some(Ok(r2)) => Some(SynthesisMetrics {
                                    sample_rate: 22_050,
                                    num_samples: r2.wav_bytes.len().saturating_sub(44) / 2,
                                    duration_ms: r2.duration_ms,
                                    synthesis_ms: r2.synthesis_ms,
                                    rtf: if r2.duration_ms > 0 {
                                        ((r2.synthesis_ms as f64) / (r2.duration_ms as f64)
                                            * 1000.0)
                                            .round()
                                            / 1000.0
                                    } else {
                                        0.0
                                    },
                                }),
                                _ => None,
                            };
                            VitsRunReport {
                                status: VitsStatus::Ready {
                                    python_exe: py.display().to_string(),
                                    script_path: script.display().to_string(),
                                    model_path: ready_model,
                                },
                                startup_ms: Some(startup_ms),
                                worker_pid,
                                turn1_cold_or_first: Some(m1),
                                turn2_warm: m2,
                            }
                        }
                        Err(err) => VitsRunReport {
                            status: err.to_status(),
                            startup_ms: Some(startup_ms),
                            worker_pid,
                            turn1_cold_or_first: None,
                            turn2_warm: None,
                        },
                    };
                    client.cancel_and_stop();
                    let _ = std::fs::remove_file(&out1);
                    let _ = std::fs::remove_file(&out2);
                    report
                }
                Err(err) => VitsRunReport {
                    status: err.to_status(),
                    startup_ms: None,
                    worker_pid: None,
                    turn1_cold_or_first: None,
                    turn2_warm: None,
                },
            }
        }
        (None, _) => VitsRunReport {
            status: VitsStatus::MissingPython {
                path: "(no --vits-python provided)".to_string(),
            },
            startup_ms: None,
            worker_pid: None,
            turn1_cold_or_first: None,
            turn2_warm: None,
        },
        (_, None) => VitsRunReport {
            status: VitsStatus::MissingScript {
                path: "(no --vits-script provided)".to_string(),
            },
            startup_ms: None,
            worker_pid: None,
            turn1_cold_or_first: None,
            turn2_warm: None,
        },
    };

    // 3. Live rodio playback + 0-100% volume sweep + echo-gate verification
    let playback = if cli.volume_sweep {
        let (label, wav) = playback_wav
            .unwrap_or_else(|| ("sine_fallback".to_string(), generate_sine_wav(440.0, 600, 24_000, 0.08)));
        match run_playback_sweep(&label, wav) {
            Ok(rep) => Some(rep),
            Err(err) => {
                eprintln!("[gate4_tts_poc] audio playback failed: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let report = Gate4Report {
        audio_diagnostics,
        sherpa: sherpa_report,
        vits: vits_report,
        playback,
    };
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    ExitCode::SUCCESS
}
