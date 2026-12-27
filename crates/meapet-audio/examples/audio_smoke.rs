//! Live `rodio` playback, real-time 0–100% volume stepping, echo-gating, and `stop()` smoke binary.

use std::thread;
use std::time::{Duration, Instant};

use meapet_audio::{
    bubble_duration_ms, generate_sine_wav, probe_audio_output, AudioOutputStatus, AudioPlayer,
};
use serde_json::json;

fn main() {
    // Exercise the actual device and playback queue without audible test tones.
    let silent = std::env::args().any(|arg| arg == "--silent");
    let gain = if silent { 0.0 } else { 1.0 };
    let diag = probe_audio_output();
    if !matches!(diag.status, AudioOutputStatus::Ready { .. }) {
        let out = json!({
            "ok": false,
            "diagnostics": diag,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        std::process::exit(1);
    }

    let player = AudioPlayer::with_hangover_ms(150).expect("init AudioPlayer");
    let wav = generate_sine_wav(440.0, 600, 24_000, gain * 0.05);
    player.set_volume_percent(0);
    let dur_ms = player.play_wav_bytes(wav).expect("play 600ms sine wav");

    let mut volume_steps = Vec::new();
    for pct in [0u8, 25, 60, 100, 10] {
        player.set_volume_percent(pct);
        volume_steps.push(json!({
            "target_percent": pct,
            "applied_percent": player.volume_percent(),
            "is_playing": player.is_playing(),
            "is_echo_gated": player.is_echo_gated(),
        }));
        thread::sleep(Duration::from_millis(80));
    }

    // Wait for natural playback completion.
    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while player.is_playing() && Instant::now() < wait_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let playing_after_finish = player.is_playing();
    let gated_during_hangover = player.is_echo_gated();

    thread::sleep(Duration::from_millis(200));
    let gated_after_hangover = player.is_echo_gated();

    // Measure stop() interruption latency on a 1500 ms clip.
    let long_wav = generate_sine_wav(330.0, 1500, 24_000, gain * 0.04);
    player.set_volume_percent(10);
    player.play_wav_bytes(long_wav).expect("play 1500ms clip");
    thread::sleep(Duration::from_millis(100));
    let playing_before_stop = player.is_playing();
    let stop_start = Instant::now();
    player.stop();
    let stop_latency_ms = stop_start.elapsed().as_secs_f64() * 1000.0;

    let ok = dur_ms == 600
        && volume_steps
            .iter()
            .all(|s| s["target_percent"] == s["applied_percent"])
        && !playing_after_finish
        && gated_during_hangover
        && !gated_after_hangover
        && playing_before_stop
        && !player.is_playing();
    let report = json!({
        "ok": ok,
        "silent": silent,
        "diagnostics": diag,
        "clip_duration_ms": dur_ms,
        "bubble_duration_ms": bubble_duration_ms(dur_ms, 2000),
        "volume_steps": volume_steps,
        "echo_gate": {
            "playing_after_finish": playing_after_finish,
            "gated_during_hangover": gated_during_hangover,
            "gated_after_hangover": gated_after_hangover,
        },
        "stop_interruption": {
            "playing_before_stop": playing_before_stop,
            "playing_after_stop": player.is_playing(),
            "gated_after_stop": player.is_echo_gated(),
            "stop_latency_ms": (stop_latency_ms * 1000.0).round() / 1000.0,
        }
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if !ok {
        std::process::exit(1);
    }
}
