//! Sibling files in a Mea sprite set. Only known suffixes are accepted from IPC.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::image_surface::PremultipliedFrame;

fn candidates(mood: &str) -> &'static [&'static str] {
    match mood {
        "neutral" => &["001", "011"],
        "happy" => &["012", "001"],
        "talking" => &["011", "012", "001"],
        "surprised" => &["192", "102"],
        "curious" => &["101", "191", "102"],
        "sad" => &["301", "302", "171", "002"],
        "shy" => &["181", "182", "601"],
        "annoyed" | "angry" => &["611", "612"],
        "melancholy" => &["002", "701", "702"],
        "embarrassed" => &["601", "181"],
        "intrigued" => &["191", "101"],
        "teary" => &["171", "301"],
        "wistful" => &["701", "702", "002"],
        "blink" => &["011", "012"],
        _ => &[],
    }
}

pub(super) fn expression_path(path: &Path, name: &str) -> Option<PathBuf> {
    let (prefix, code) = path.file_stem()?.to_str()?.rsplit_once('_')?;
    if !prefix.starts_with("mea") || code.len() != 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ext = path.extension()?.to_str()?;
    let sibling = |suffix: &str| path.with_file_name(format!("{prefix}_{suffix}.{ext}"));
    if name.len() == 3 && name.bytes().all(|b| b.is_ascii_digit()) {
        let candidate = sibling(name);
        return candidate.is_file().then_some(candidate);
    }
    candidates(name)
        .iter()
        .map(|s| sibling(s))
        .find(|p| p.is_file())
}

/// Keep only the active expression and blink frame. Invalidate both on resize.
pub(super) struct Blink {
    pub open: PremultipliedFrame,
    pub closed: Option<PremultipliedFrame>,
    pub deadline: Instant,
    pub showing_closed: bool,
}

impl Blink {
    pub fn new(frame: &PremultipliedFrame) -> Self {
        Self {
            open: frame.clone(),
            closed: None,
            deadline: Instant::now() + Duration::from_secs(4),
            showing_closed: false,
        }
    }

    pub fn tick(&mut self, now: Instant) -> Option<&PremultipliedFrame> {
        let closed = self.closed.as_ref()?;
        if now < self.deadline {
            return None;
        }
        self.showing_closed = !self.showing_closed;
        self.deadline = now + Duration::from_millis(if self.showing_closed { 145 } else { 4100 });
        Some(if self.showing_closed {
            closed
        } else {
            &self.open
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blink_restores_the_active_expression() {
        let image = |byte| PremultipliedFrame {
            width: 1,
            height: 1,
            straight_rgba: vec![byte, 0, 0, 255],
            premul_rgba: vec![byte, 0, 0, 255],
            premul_bgra: vec![0, 0, byte, 255],
        };
        let mut blink = Blink::new(&image(1));
        blink.closed = Some(image(2));
        let now = blink.deadline;
        assert!(blink.tick(now - Duration::from_millis(1)).is_none());
        assert_eq!(blink.tick(now).unwrap().straight_rgba[0], 2);
        assert_eq!(
            blink
                .tick(now + Duration::from_millis(145))
                .unwrap()
                .straight_rgba[0],
            1
        );
    }

    #[test]
    fn switches_only_inside_the_current_outfit_and_skips_missing_variants() {
        let dir = std::env::temp_dir().join(format!("mea-outfit-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for name in [
            "mea01A_001.webp",
            "mea01A_011.webp",
            "mea01A_191.webp",
            "mea02A_101.webp",
        ] {
            std::fs::write(dir.join(name), []).unwrap();
        }
        let base = dir.join("mea01A_001.webp");
        assert_eq!(
            expression_path(&base, "curious"),
            Some(dir.join("mea01A_191.webp"))
        );
        assert_eq!(
            expression_path(&base, "blink"),
            Some(dir.join("mea01A_011.webp"))
        );
        assert_eq!(expression_path(&base, "happy"), Some(base.clone()));
        assert!(expression_path(&base, "../191").is_none());
        assert!(expression_path(&dir.join("custom.png"), "blink").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
