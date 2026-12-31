//! Non-executable interaction plugins. The desktop only opens the registry read-only.
pub mod voice;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::Duration,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const MAX_PACKAGE: usize = 64 * 1024;

fn digest(mut input: impl Read) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut input, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

async fn download(source: &str) -> Result<reqwest::Response> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(1800))
        .build()?
        .get(source)
        .send()
        .await?
        .error_for_status()?)
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Plugin {
    api: u32,
    id: String,
    version: String,
    reactions: Vec<Reaction>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reaction {
    pub zone: String,
    pub text: String,
    pub mood: String,
}

fn parse(raw: &[u8]) -> Result<(Plugin, Version)> {
    if raw.len() > MAX_PACKAGE {
        return Err("plugin exceeds 64 KiB".into());
    }
    let p: Plugin = serde_json::from_slice(raw)?;
    if p.api != 1
        || p.id.is_empty()
        || p.id.len() > 64
        || !p
            .id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
    {
        return Err("unsupported plugin API or invalid id".into());
    }
    let version = Version::parse(&p.version)?;
    if !version.build.is_empty() || p.reactions.is_empty() || p.reactions.len() > 128 {
        return Err("invalid version or reaction count".into());
    }
    for r in &p.reactions {
        if !matches!(r.zone.as_str(), "upper" | "lower_left" | "lower_right")
            || r.text.trim().is_empty()
            || r.text.chars().count() > 160
            || r.text.chars().any(char::is_control)
            || r.mood.is_empty()
            || r.mood.len() > 32
            || !r.mood.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        {
            return Err("invalid reaction".into());
        }
    }
    Ok((p, version))
}

#[derive(Serialize, Debug)]
pub struct Installed {
    pub id: String,
    pub version: String,
    pub enabled: bool,
    pub previous: Option<String>,
    pub sha256: String,
}

pub struct Registry(Connection);

impl Registry {
    pub fn open(data: &Path) -> Result<Self> {
        let dir = data.join("addons");
        fs::create_dir_all(&dir)?;
        let db = Connection::open(dir.join("plugins.db"))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS plugins(
            id TEXT PRIMARY KEY, version TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
            body BLOB NOT NULL, sha TEXT NOT NULL, prev_version TEXT, prev_body BLOB, prev_sha TEXT
        );",
        )?;
        Ok(Self(db))
    }

    pub fn list(&self) -> Result<Vec<Installed>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,version,enabled,prev_version,sha FROM plugins ORDER BY id")?;
        let rows = stmt.query_map([], |row| {
            Ok(Installed {
                id: row.get(0)?,
                version: row.get(1)?,
                enabled: row.get(2)?,
                previous: row.get(3)?,
                sha256: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Updates must name the installed plugin. Retain its enabled flag and one rollback copy.
    pub fn apply(
        &mut self,
        raw: &[u8],
        update_id: Option<&str>,
        expected: Option<&str>,
    ) -> Result<()> {
        let sha = digest(raw)?;
        if expected.is_some_and(|h| !h.eq_ignore_ascii_case(&sha)) {
            return Err("SHA-256 mismatch".into());
        }
        let (p, version) = parse(raw)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(id) = update_id {
            if p.id != id {
                return Err("plugin id mismatch".into());
            }
            let current: String = tx
                .query_row("SELECT version FROM plugins WHERE id=?", [id], |r| r.get(0))
                .optional()?
                .ok_or("plugin not installed")?;
            if version <= Version::parse(&current)? {
                return Err("update must be newer".into());
            }
            tx.execute(
                "UPDATE plugins SET prev_version=version,prev_body=body,prev_sha=sha,
                         version=?1,body=?2,sha=?3 WHERE id=?4",
                params![p.version, raw, sha, id],
            )?;
        } else {
            tx.execute(
                "INSERT INTO plugins(id,version,body,sha) VALUES(?,?,?,?)",
                params![p.id, p.version, raw, sha],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub async fn import(
        &mut self,
        source: &str,
        id: Option<&str>,
        sha: Option<&str>,
    ) -> Result<()> {
        let mut raw = Vec::new();
        if source.starts_with("https://") {
            if !sha.is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err("an independent SHA-256 is required for remote plugins".into());
            }
            let mut response = download(source).await?;
            while let Some(chunk) = response.chunk().await? {
                if raw.len() + chunk.len() > MAX_PACKAGE {
                    return Err("plugin too large".into());
                }
                raw.extend_from_slice(&chunk);
            }
        } else {
            fs::File::open(source)?
                .take(MAX_PACKAGE as u64 + 1)
                .read_to_end(&mut raw)?;
        }
        self.apply(&raw, id, sha)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        if self.0.execute(
            "UPDATE plugins SET enabled=? WHERE id=?",
            params![enabled, id],
        )? == 0
        {
            return Err("plugin not installed".into());
        }
        Ok(())
    }

    pub fn rollback(&self, id: &str) -> Result<()> {
        if self.0.execute("UPDATE plugins SET version=prev_version,body=prev_body,sha=prev_sha,
              prev_version=NULL,prev_body=NULL,prev_sha=NULL WHERE id=? AND prev_version IS NOT NULL",[id])?==0 {
            return Err("no previous version".into())
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        if self.0.execute("DELETE FROM plugins WHERE id=?", [id])? == 0 {
            return Err("plugin not installed".into());
        }
        Ok(())
    }
}

/// Each click reads a committed snapshot. Locks or invalid packages fall back to built-in behavior.
pub fn reaction(data: &Path, zone: &str, seq: usize) -> Option<Reaction> {
    let db = Connection::open_with_flags(
        data.join("addons/plugins.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    db.busy_timeout(Duration::ZERO).ok()?;
    let mut stmt=db.prepare("SELECT id,version,body,sha FROM plugins WHERE enabled=1 AND length(body)<=65536 ORDER BY id").ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut choices = Vec::new();
    while let Some(row) = rows.next().ok()? {
        let body: Vec<u8> = row.get(2).ok()?;
        if digest(body.as_slice()).ok()? != row.get::<_, String>(3).ok()? {
            continue;
        }
        let Ok((p, _)) = parse(&body) else { continue };
        if p.id != row.get::<_, String>(0).ok()? || p.version != row.get::<_, String>(1).ok()? {
            continue;
        }
        choices.extend(p.reactions.into_iter().filter(|r| r.zone == zone));
    }
    if choices.is_empty() {
        return None;
    }
    Some(choices.swap_remove(seq % choices.len()))
}
