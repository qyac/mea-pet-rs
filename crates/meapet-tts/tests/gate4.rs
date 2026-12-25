use serde_json::Value;
use std::process::Command;

#[test]
fn known_file_that_is_not_a_library_is_a_load_failure() {
    let output = Command::new(env!("CARGO_BIN_EXE_gate4_tts_poc"))
        .args(["--doctor", "--sherpa-lib", "./Cargo.toml"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["sherpa"]["status"]["state"], "load_failed");
}

#[test]
fn explicit_missing_model_cannot_pass_a_synthesis_run() {
    let output = Command::new(env!("CARGO_BIN_EXE_gate4_tts_poc"))
        .args(["--sherpa-model", "this-model-does-not-exist"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["sherpa"]["status"]["state"], "missing_model");
    assert!(!output.status.success());
}

#[test]
fn doctor_checks_ready_banner_instead_of_just_files() {
    let script = std::env::temp_dir().join(format!("meapet-no-ready-{}.py", std::process::id()));
    std::fs::write(&script, "raise SystemExit(3)").unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let output = Command::new(env!("CARGO_BIN_EXE_gate4_tts_poc"))
        .args([
            "--doctor",
            "--doctor-format",
            "json",
            "--vits-python",
            python,
            "--vits-script",
        ])
        .arg(&script)
        .output()
        .unwrap();
    std::fs::remove_file(script).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["vits"]["status"]["state"], "startup_failed");
    assert!(report.get("playback").is_none());
}

#[test]
fn measures_float_wav_and_does_not_hide_a_failed_warm_turn() {
    let script = std::env::temp_dir().join(format!("meapet-warm-{}.py", std::process::id()));
    std::fs::write(&script, r#"
import json, struct, sys
print('{"event":"ready"}',flush=True)
for i, line in enumerate(sys.stdin):
    r=json.loads(line)
    if i:
        print(json.dumps(dict(id=r['id'],ok=False,error='PRIVATE_TEXT')),flush=True)
        continue
    data=bytes(1600*4)
    fmt=struct.pack('<HHIIHHH',3,1,16000,64000,4,32,0)
    payload=b'WAVEfmt '+struct.pack('<I',len(fmt))+fmt+b'fact'+struct.pack('<II',4,1600)+b'data'+struct.pack('<I',len(data))+data
    with open(r['output'],'wb') as f: f.write(b'RIFF'+struct.pack('<I',len(payload))+payload)
    print(json.dumps(dict(id=r['id'],ok=True,output=r['output'])),flush=True)
"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gate4_tts_poc"))
        .args([
            "--vits-python",
            if cfg!(windows) { "python" } else { "python3" },
            "--vits-script",
        ])
        .arg(&script)
        .output()
        .unwrap();
    std::fs::remove_file(script).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let first = &report["vits"]["turn1_cold_or_first"];
    assert_eq!(first["sample_rate"], 16000);
    assert_eq!(first["num_samples"], 1600);
    assert_eq!(first["duration_ms"], 100);
    assert_eq!(report["vits"]["status"]["state"], "synthesis_failed");
    assert!(!report.to_string().contains("PRIVATE_TEXT"));
    assert!(!output.status.success());
}
