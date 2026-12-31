use meapet_addons::{reaction, Registry};
use std::{fs, path::PathBuf};

const ONE: &[u8] = include_bytes!("../../../examples/plugins/greeting-1.json");
const TWO: &[u8] = include_bytes!("../../../examples/plugins/greeting-2.json");

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mea-reg-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn invalid_updates_are_atomic_and_disable_survives_upgrade() {
    let root = Temp::new("update");
    let mut reg = Registry::open(&root.0).unwrap();
    reg.apply(ONE, None, None).unwrap();
    assert!(reg.apply(TWO, None, None).is_err());
    assert!(reg.apply(TWO, Some("other"), None).is_err());
    assert!(reg
        .apply(TWO, Some("greeting"), Some(&"0".repeat(64)))
        .is_err());
    assert!(reg.apply(ONE, Some("greeting"), None).is_err());
    assert!(reg.rollback("greeting").is_err());
    assert_eq!(reaction(&root.0, "upper", 0).unwrap().text, "欢迎回来！");
    reg.set_enabled("greeting", false).unwrap();
    reg.apply(TWO, Some("greeting"), None).unwrap();
    assert!(reaction(&root.0, "upper", 0).is_none());
    assert!(reg.apply(ONE, Some("greeting"), None).is_err());
    let p = reg.list().unwrap().pop().unwrap();
    assert_eq!(p.previous.as_deref(), Some("1.0.0"));
    assert_eq!(p.version, "1.1.0");
    reg.rollback("greeting").unwrap();
    assert!(!reg.list().unwrap()[0].enabled);
    reg.remove("greeting").unwrap();
    assert!(reg.list().unwrap().is_empty());
}

#[tokio::test]
async fn reject_remote_without_digest_and_unsupported_packages() {
    let root = Temp::new("invalid");
    let mut reg = Registry::open(&root.0).unwrap();
    assert!(reg
        .import("https://example.invalid/test", None, None)
        .await
        .unwrap_err()
        .to_string()
        .contains("SHA-256"));
    for (from, to) in [
        ("greeting", "../greeting"),
        ("upper", "unknown"),
        ("1.0.0", "1.0"),
        ("\"api\": 1", "\"api\": 2"),
        ("\"api\": 1", "\"api\": 1,\"exec\":\"test\""),
    ] {
        let raw = std::str::from_utf8(ONE).unwrap().replace(from, to);
        assert!(reg.apply(raw.as_bytes(), None, None).is_err());
    }
    assert!(reg.apply(&vec![b' '; 65537], None, None).is_err());
    assert!(reg.list().unwrap().is_empty());
}

#[test]
fn corrupted_content_is_not_displayed() {
    let root = Temp::new("corrupt");
    Registry::open(&root.0)
        .unwrap()
        .apply(ONE, None, None)
        .unwrap();
    let conn = rusqlite::Connection::open(root.0.join("addons/plugins.db")).unwrap();
    conn.execute("UPDATE plugins SET sha='invalid'", [])
        .unwrap();
    assert!(reaction(&root.0, "upper", 0).is_none());
}
