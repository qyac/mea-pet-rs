//! Offline ONNX & VITS/GPT-SoVITS voice pack discovery and inspection (Phase 3C).
//!
//! Scans configured local voice directories without downloading or executing untrusted code,
//! reporting honest pack readiness and missing files for `meapet-panel` and `--doctor`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Discovered offline voice pack summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePackInfo {
    /// `"sherpa_onnx"` | `"vits"` | `"gpt_sovits"`
    pub kind: String,
    pub name: String,
    pub path: String,
    pub ready: bool,
    pub files_found: Vec<String>,
    pub missing_files: Vec<String>,
}

/// Inspects a single directory and classifies it if it looks like an ONNX / VITS / GSV voice pack.
pub fn inspect_voice_pack_dir(dir: &Path) -> Option<VoicePackInfo> {
    if !dir.is_dir() {
        return None;
    }
    let entries: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    if entries.is_empty() {
        return None;
    }

    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("voice-pack")
        .to_string();

    let has_onnx = entries.iter().any(|n| n.to_ascii_lowercase().ends_with(".onnx"));
    let has_tokens = entries.iter().any(|n| n.eq_ignore_ascii_case("tokens.txt"));
    if has_onnx || has_tokens {
        let mut missing = Vec::new();
        if !has_onnx {
            missing.push("*.onnx".to_string());
        }
        if !has_tokens {
            missing.push("tokens.txt".to_string());
        }
        return Some(VoicePackInfo {
            kind: "sherpa_onnx".to_string(),
            name,
            path: dir.display().to_string(),
            ready: missing.is_empty(),
            files_found: entries,
            missing_files: missing,
        });
    }

    let has_ckpt = entries.iter().any(|n| n.to_ascii_lowercase().ends_with(".ckpt"));
    let has_pth = entries.iter().any(|n| n.to_ascii_lowercase().ends_with(".pth"));
    let has_config = entries.iter().any(|n| n.eq_ignore_ascii_case("config.json"));
    if has_ckpt {
        let mut missing = Vec::new();
        if !has_pth {
            missing.push("*.pth (SoVITS weights)".to_string());
        }
        return Some(VoicePackInfo {
            kind: "gpt_sovits".to_string(),
            name,
            path: dir.display().to_string(),
            ready: missing.is_empty(),
            files_found: entries,
            missing_files: missing,
        });
    }
    if has_pth || has_config {
        let mut missing = Vec::new();
        if !has_pth {
            missing.push("*.pth".to_string());
        }
        if !has_config {
            missing.push("config.json".to_string());
        }
        return Some(VoicePackInfo {
            kind: "vits".to_string(),
            name,
            path: dir.display().to_string(),
            ready: missing.is_empty(),
            files_found: entries,
            missing_files: missing,
        });
    }

    None
}

/// Scans candidate root directories (plus 1-level subdirectories) for offline voice packs.
pub fn scan_voice_packs(roots: &[PathBuf]) -> Vec<VoicePackInfo> {
    let mut found = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        if let Some(info) = inspect_voice_pack_dir(root) {
            if seen.insert(info.path.clone()) {
                found.push(info);
            }
        }
        if let Ok(entries) = fs::read_dir(root) {
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            for sub in subdirs {
                if let Some(info) = inspect_voice_pack_dir(&sub) {
                    if seen.insert(info.path.clone()) {
                        found.push(info);
                    }
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_onnx_vits_and_gpt_sovits_packs_honestly() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("meapet_vpacks_{ts}"));
        let onnx_dir = root.join("mea-onnx");
        let gsv_dir = root.join("mea-gsv");
        let incomplete_vits = root.join("broken-vits");
        fs::create_dir_all(&onnx_dir).unwrap();
        fs::create_dir_all(&gsv_dir).unwrap();
        fs::create_dir_all(&incomplete_vits).unwrap();

        fs::write(onnx_dir.join("model.onnx"), b"onnx").unwrap();
        fs::write(onnx_dir.join("tokens.txt"), b"tok").unwrap();

        fs::write(gsv_dir.join("mea.ckpt"), b"gpt").unwrap();
        fs::write(gsv_dir.join("mea.pth"), b"sovits").unwrap();

        fs::write(incomplete_vits.join("config.json"), b"{}").unwrap();

        let packs = scan_voice_packs(std::slice::from_ref(&root));
        assert_eq!(packs.len(), 3);
        let onnx = packs.iter().find(|p| p.name == "mea-onnx").unwrap();
        assert_eq!(onnx.kind, "sherpa_onnx");
        assert!(onnx.ready);

        let gsv = packs.iter().find(|p| p.name == "mea-gsv").unwrap();
        assert_eq!(gsv.kind, "gpt_sovits");
        assert!(gsv.ready);

        let broken = packs.iter().find(|p| p.name == "broken-vits").unwrap();
        assert_eq!(broken.kind, "vits");
        assert!(!broken.ready);
        assert_eq!(broken.missing_files, vec!["*.pth"]);

        let _ = fs::remove_dir_all(&root);
    }
}
