//! Headless SQLite Schema v6 compatible memory store, sparse semantic retrieval,
//! 7-tier affection system, and isolated conversation timeline persistence.
//!
//! Strictly UI-free: zero window, graphics, or WebView dependencies.

pub mod embedding;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use meapet_protocol::{
    ConversationKey, FileAttachmentMeta, ReplySegment, SystemTimelineEntry, TurnStatus,
    TurnTranscript,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use embedding::{
    compute_embedding, cosine_similarity_sparse, has_contradiction, hybrid_score, token_hash,
    VECTOR_DIM,
};

/// Locked SQLite schema version (compatible with legacy Python `mea_memory.db` v6).
pub const SCHEMA_VERSION: i64 = 6;
pub const MAX_MEMORIES: usize = 2000;
pub const AFFECTION_MIN: i64 = 0;
pub const AFFECTION_MAX: i64 = 100;
pub const AFFECTION_DAILY_CAP: i64 = 15;

pub const DECAY_DAYS: f64 = 7.0;
pub const DECAY_FLOOR_FACT: i64 = 1;
pub const DECAY_FLOOR_SUMMARY: i64 = 2;
pub const CONSOLIDATION_SIMILARITY: f64 = 0.85;
pub const PRUNE_DAYS: f64 = 30.0;
pub const PRUNE_IMPORTANCE_FLOOR: i64 = 1;
pub const SUMMARIZED_CHAT_RETENTION_DAYS: f64 = 30.0;
pub const MAX_CONSOLIDATION_MEMORIES: usize = 200;

/// One tier in the 7-tier affection ladder (`HANDOFF.md` §4 & `db.py`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectionTier {
    pub threshold: i64,
    pub label: &'static str,
    pub description: &'static str,
}

pub const AFFECTION_TIERS: [AffectionTier; 7] = [
    AffectionTier {
        threshold: 0,
        label: "陌生人",
        description: "……你是谁？别靠近我喵。",
    },
    AffectionTier {
        threshold: 10,
        label: "认识",
        description: "嗯，记得你。有事快说喵。",
    },
    AffectionTier {
        threshold: 30,
        label: "熟人",
        description: "又来啦。真是闲得慌喵。",
    },
    AffectionTier {
        threshold: 50,
        label: "朋友",
        description: "哼，才不是特意等你的喵。",
    },
    AffectionTier {
        threshold: 70,
        label: "好朋友",
        description: "……其实，和你聊天也不算太讨厌喵。",
    },
    AffectionTier {
        threshold: 85,
        label: "亲密",
        description: "你来的话，我……稍微有点开心喵。",
    },
    AffectionTier {
        threshold: 95,
        label: "挚友",
        description: "你是我少数不讨厌的人类喵。",
    },
];

pub fn affection_tier_for(affection: i64) -> AffectionTier {
    let mut tier = AFFECTION_TIERS[0];
    for candidate in AFFECTION_TIERS {
        if affection >= candidate.threshold {
            tier = candidate;
        }
    }
    tier
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: i64,
    pub content: String,
    pub importance: i64,
    pub source: String,
    pub created: f64,
    pub last_recalled: Option<f64>,
    pub tags: Vec<String>,
    pub metadata: Value,
    pub memory_type: String,
    pub decay_factor: f64,
    pub updated: f64,
    pub access_count: i64,
    pub source_ids: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatRecord {
    pub role: String,
    pub content: String,
    pub mood: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceReport {
    pub decayed: usize,
    pub deduplicated: usize,
    pub consolidated: usize,
    pub pruned_memories: usize,
    pub pruned_summarized_chats: usize,
    pub capped_memories: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDiagnostics {
    pub path: String,
    pub schema_version: i64,
    pub memory_count: i64,
    pub turn_count: i64,
    pub affection: i64,
    pub affection_tier: String,
    pub backup_created: Option<String>,
}

struct DbInner {
    conn: Connection,
    emb_cache: HashMap<i64, Vec<(usize, f64)>>,
    emb_cache_loaded: bool,
}

/// Thread-safe SQLite memory store directly compatible with legacy Schema v6.
pub struct MemoryStore {
    path: Option<PathBuf>,
    backup_created: Option<PathBuf>,
    inner: Mutex<DbInner>,
}

fn unix_now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn content_sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

impl MemoryStore {
    /// Opens an on-disk SQLite memory database, backing up as `mea_memory.db.bak.<timestamp>`
    /// if an existing database requires a schema upgrade.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create memory dir: {e}"))?;
            }
        }
        let existed_non_empty = path
            .metadata()
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false);

        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open sqlite db '{}': {e}", path.display()))?;
        Self::init_from_connection(conn, Some(path.to_path_buf()), existed_non_empty)
    }

    /// Opens an isolated in-memory SQLite database (ideal for headless unit tests).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn =
            Connection::open_in_memory().map_err(|e| format!("open in-memory sqlite failed: {e}"))?;
        Self::init_from_connection(conn, None, false)
    }

    fn init_from_connection(
        conn: Connection,
        path: Option<PathBuf>,
        existed_non_empty: bool,
    ) -> Result<Self, String> {
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=3000;");

        // Check existing schema version BEFORE running any migration so we can back up first.
        let mut backup_created = None;
        if existed_non_empty {
            if let Some(ref db_path) = path {
                let existing_ver = read_existing_schema_version(&conn);
                if existing_ver < SCHEMA_VERSION {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let file_name = db_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("mea_memory.db");
                    let backup_path = db_path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(format!("{file_name}.bak.{ts}"));
                    fs::copy(db_path, &backup_path).map_err(|e| {
                        format!(
                            "failed to back up database before schema upgrade to '{}': {e}",
                            backup_path.display()
                        )
                    })?;
                    backup_created = Some(backup_path);
                }
            }
        }

        init_tables(&conn)?;
        migrate_schema(&conn)?;
        ensure_defaults(&conn)?;

        Ok(Self {
            path,
            backup_created,
            inner: Mutex::new(DbInner {
                conn,
                emb_cache: HashMap::new(),
                emb_cache_loaded: false,
            }),
        })
    }

    /// Returns the backup path if a pre-upgrade backup was created during `open()`.
    pub fn backup_created(&self) -> Option<&Path> {
        self.backup_created.as_deref()
    }

    /// Returns the recorded schema version from `memory_schema_version`.
    pub fn schema_version(&self) -> i64 {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        read_existing_schema_version(&guard.conn)
    }

    /// Produces a safe diagnostics snapshot for `--doctor --doctor-format json`.
    pub fn diagnostics(&self) -> MemoryDiagnostics {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let schema_version = read_existing_schema_version(&guard.conn);
        let memory_count: i64 = guard
            .conn
            .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))
            .unwrap_or(0);
        let turn_count: i64 = guard
            .conn
            .query_row("SELECT COUNT(*) FROM conversation_turns", [], |r| r.get(0))
            .unwrap_or(0);
        let affection = get_state_conn(&guard.conn, "affection", "5")
            .parse::<i64>()
            .unwrap_or(5);
        let tier = affection_tier_for(affection);
        MemoryDiagnostics {
            path: self
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| ":memory:".to_string()),
            schema_version,
            memory_count,
            turn_count,
            affection,
            affection_tier: tier.label.to_string(),
            backup_created: self
                .backup_created
                .as_ref()
                .map(|p| p.display().to_string()),
        }
    }

    // ========================
    // State & Affection
    // ========================

    pub fn get_state(&self, key: &str, default: &str) -> String {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        get_state_conn(&guard.conn, key, default)
    }

    pub fn set_state(&self, key: &str, value: &str) -> Result<(), String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        set_state_conn(&guard.conn, key, value)
    }

    pub fn get_affection(&self) -> i64 {
        self.get_state("affection", "5").parse::<i64>().unwrap_or(5)
    }

    pub fn get_affection_tier(&self) -> AffectionTier {
        affection_tier_for(self.get_affection())
    }

    /// Adds affection respecting the daily cap (`15`) and `[0, 100]` range.
    /// Returns the tier upgrade line if a new tier threshold was crossed.
    pub fn add_affection(&self, delta: i64) -> Result<Option<&'static str>, String> {
        if delta <= 0 {
            return Ok(None);
        }
        let today = Local::now().format("%Y-%m-%d").to_string();
        let gained_key = format!("affection_gained_{today}");
        let mut upgrade_event: Option<(i64, i64, AffectionTier)> = None;

        {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let gained_today = get_state_conn(&guard.conn, &gained_key, "0")
                .parse::<i64>()
                .unwrap_or(0);
            if gained_today >= AFFECTION_DAILY_CAP {
                return Ok(None);
            }
            let actual = delta.min(AFFECTION_DAILY_CAP - gained_today);
            let current = get_state_conn(&guard.conn, "affection", "5")
                .parse::<i64>()
                .unwrap_or(5);
            let new_val = (current + actual).clamp(AFFECTION_MIN, AFFECTION_MAX);
            if new_val == current {
                return Ok(None);
            }
            set_state_conn(&guard.conn, "affection", &new_val.to_string())?;
            set_state_conn(
                &guard.conn,
                &gained_key,
                &(gained_today + actual).to_string(),
            )?;
            let old_tier = affection_tier_for(current);
            let new_tier = affection_tier_for(new_val);
            if new_tier.threshold > old_tier.threshold {
                upgrade_event = Some((current, new_val, new_tier));
            }
        }

        if let Some((old_val, new_val, tier)) = upgrade_event {
            self.add_event(
                "milestone",
                &format!("好感度升级：{}（{old_val}→{new_val}）", tier.label),
                &serde_json::json!({}),
            )?;
            return Ok(Some(tier.description));
        }
        Ok(None)
    }

    pub fn get_mood(&self) -> String {
        self.get_state("mood", "平静")
    }

    pub fn set_mood(&self, mood: &str) -> Result<(), String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        set_state_conn(&guard.conn, "mood", mood)?;
        set_state_conn(&guard.conn, "mood_updated", &unix_now_f64().to_string())?;
        Ok(())
    }

    pub fn add_event(&self, event_type: &str, description: &str, data: &Value) -> Result<(), String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let data_json = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
        guard
            .conn
            .execute(
                "INSERT INTO events (event_type, description, data, timestamp) VALUES (?1, ?2, ?3, ?4)",
                params![event_type, description, data_json, unix_now_f64()],
            )
            .map_err(|e| format!("insert event failed: {e}"))?;
        Ok(())
    }

    // ========================
    // Chat History
    // ========================

    pub fn add_chat(&self, role: &str, content: &str, mood: &str) -> Result<i64, String> {
        let now = unix_now_f64();
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .conn
            .execute(
                "INSERT INTO chat_history (role, content, mood, timestamp, summarized) VALUES (?1, ?2, ?3, ?4, 0)",
                params![role, content, mood, now],
            )
            .map_err(|e| format!("insert chat_history failed: {e}"))?;
        let row_id = guard.conn.last_insert_rowid();
        set_state_conn(&guard.conn, "last_chat", &now.to_string())?;
        if role == "mea" || role == "assistant" {
            let total = get_state_conn(&guard.conn, "total_chats", "0")
                .parse::<i64>()
                .unwrap_or(0);
            set_state_conn(&guard.conn, "total_chats", &(total + 1).to_string())?;
        }
        let first_met = get_state_conn(&guard.conn, "first_met", &now.to_string())
            .parse::<f64>()
            .unwrap_or(now);
        let days = ((now - first_met).max(0.0) / 86_400.0) as i64 + 1;
        let old_days = get_state_conn(&guard.conn, "total_days", "0")
            .parse::<i64>()
            .unwrap_or(0);
        if days > old_days {
            set_state_conn(&guard.conn, "total_days", &days.to_string())?;
        }
        Ok(row_id)
    }

    pub fn get_recent_chats(
        &self,
        limit: usize,
        exclude_summarized: bool,
    ) -> Result<Vec<ChatRecord>, String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let sql = if exclude_summarized {
            "SELECT role, content, mood, timestamp FROM chat_history WHERE summarized = 0 ORDER BY id DESC LIMIT ?1"
        } else {
            "SELECT role, content, mood, timestamp FROM chat_history ORDER BY id DESC LIMIT ?1"
        };
        let mut stmt = guard
            .conn
            .prepare(sql)
            .map_err(|e| format!("prepare get_recent_chats failed: {e}"))?;
        let mut rows: Vec<ChatRecord> = stmt
            .query_map(params![limit as i64], |row| {
                Ok(ChatRecord {
                    role: row.get(0)?,
                    content: row.get(1)?,
                    mood: row.get::<_, Option<String>>(2)?.unwrap_or_else(|| "neutral".to_string()),
                    timestamp: row.get(3)?,
                })
            })
            .map_err(|e| format!("query get_recent_chats failed: {e}"))?
            .filter_map(Result::ok)
            .collect();
        rows.reverse();
        Ok(rows)
    }

    /// Marks specific `chat_history` row IDs as summarized (`summarized = 1`).
    pub fn mark_chats_summarized(&self, ids: &[i64]) -> Result<(), String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for &id in ids {
            guard
                .conn
                .execute("UPDATE chat_history SET summarized = 1 WHERE id = ?1", params![id])
                .map_err(|e| format!("mark_chats_summarized failed: {e}"))?;
        }
        Ok(())
    }

    // ========================
    // Isolated Conversation Timeline (`conversation_turns`)
    // ========================

    /// Persists a terminal turn and trims per `ConversationKey` to `max_turns` (0..=100).
    /// Privacy invariant: `file_attachments` stores ONLY `[{file_name, sha256}]`.
    pub fn save_conversation_turn(
        &self,
        turn: &TurnTranscript,
        max_turns: usize,
    ) -> Result<(), String> {
        let limit = max_turns.min(100);
        let key = &turn.conversation_key;
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        if limit == 0 {
            guard
                .conn
                .execute(
                    "DELETE FROM conversation_turns WHERE mode = ?1 AND profile_id = ?2 AND session_id = ?3",
                    params![key.mode, key.profile_id, key.session_id],
                )
                .map_err(|e| format!("clear conversation_turns failed: {e}"))?;
            return Ok(());
        }

        let segments_json = serde_json::to_string(&turn.segments)
            .map_err(|e| format!("serialize segments failed: {e}"))?;
        let system_json = serde_json::to_string(&turn.system_entries)
            .map_err(|e| format!("serialize system_entries failed: {e}"))?;
        // Privacy lock: strictly serialize only {file_name, sha256}
        let sanitized_attachments: Vec<FileAttachmentMeta> = turn
            .file_attachments
            .iter()
            .filter(|a| !a.file_name.is_empty() && !a.sha256.is_empty())
            .cloned()
            .collect();
        let attachments_json = serde_json::to_string(&sanitized_attachments)
            .map_err(|e| format!("serialize file_attachments failed: {e}"))?;

        guard
            .conn
            .execute(
                "INSERT INTO conversation_turns (
                    mode, profile_id, session_id, turn_id, source, user_text,
                    segments, system_entries, file_attachments, created_at, updated_at,
                    status, error_text
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(mode, profile_id, session_id, turn_id) DO UPDATE SET
                    source = excluded.source,
                    user_text = excluded.user_text,
                    segments = excluded.segments,
                    system_entries = excluded.system_entries,
                    file_attachments = excluded.file_attachments,
                    created_at = excluded.created_at,
                    updated_at = excluded.updated_at,
                    status = excluded.status,
                    error_text = excluded.error_text",
                params![
                    key.mode,
                    key.profile_id,
                    key.session_id,
                    turn.turn_id,
                    turn.source,
                    turn.user_text,
                    segments_json,
                    system_json,
                    attachments_json,
                    turn.created_at,
                    turn.updated_at,
                    turn.status.as_str(),
                    turn.error_text,
                ],
            )
            .map_err(|e| format!("upsert conversation_turns failed: {e}"))?;

        guard
            .conn
            .execute(
                "DELETE FROM conversation_turns
                 WHERE mode = ?1 AND profile_id = ?2 AND session_id = ?3
                   AND turn_id NOT IN (
                     SELECT turn_id FROM conversation_turns
                     WHERE mode = ?1 AND profile_id = ?2 AND session_id = ?3
                     ORDER BY updated_at DESC, turn_id DESC
                     LIMIT ?4
                   )",
                params![key.mode, key.profile_id, key.session_id, limit as i64],
            )
            .map_err(|e| format!("trim conversation_turns failed: {e}"))?;

        Ok(())
    }

    /// Loads recent persisted turns (optionally filtered by `ConversationKey`), skipping corrupt rows.
    pub fn load_conversation_turns(
        &self,
        filter_key: Option<&ConversationKey>,
        max_total: usize,
    ) -> Result<Vec<TurnTranscript>, String> {
        let limit = max_total.min(5000);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut turns = Vec::new();

        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Option<TurnTranscript>> {
            let mode: String = row.get(0)?;
            let profile_id: String = row.get(1)?;
            let session_id: String = row.get(2)?;
            let turn_id: String = row.get(3)?;
            let source: String = row.get(4)?;
            let user_text: String = row.get(5)?;
            let raw_segments: String = row.get(6)?;
            let raw_entries: String = row.get(7)?;
            let raw_attachments: String = row.get::<_, Option<String>>(8)?.unwrap_or_else(|| "[]".to_string());
            let created_at: f64 = row.get(9)?;
            let updated_at: f64 = row.get(10)?;
            let status_str: String = row.get(11)?;
            let error_text: String = row.get(12)?;

            let segments: Vec<ReplySegment> = match serde_json::from_str(&raw_segments) {
                Ok(v) => v,
                Err(_) => return Ok(None),
            };
            let system_entries: Vec<SystemTimelineEntry> =
                serde_json::from_str(&raw_entries).unwrap_or_default();
            let file_attachments: Vec<FileAttachmentMeta> =
                serde_json::from_str(&raw_attachments).unwrap_or_default();

            Ok(Some(TurnTranscript {
                conversation_key: ConversationKey::new(mode, profile_id, session_id),
                turn_id,
                source,
                user_text,
                segments,
                system_entries,
                file_attachments,
                created_at,
                updated_at,
                status: TurnStatus::from_db_str(&status_str),
                error_text,
            }))
        };

        if let Some(key) = filter_key {
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT mode, profile_id, session_id, turn_id, source, user_text,
                            segments, system_entries, file_attachments, created_at, updated_at,
                            status, error_text
                     FROM conversation_turns
                     WHERE mode = ?1 AND profile_id = ?2 AND session_id = ?3
                     ORDER BY updated_at DESC, turn_id DESC
                     LIMIT ?4",
                )
                .map_err(|e| format!("prepare load_conversation_turns failed: {e}"))?;
            let iter = stmt
                .query_map(
                    params![key.mode, key.profile_id, key.session_id, limit as i64],
                    map_row,
                )
                .map_err(|e| format!("query load_conversation_turns failed: {e}"))?;
            for item in iter.flatten().flatten() {
                turns.push(item);
            }
        } else {
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT mode, profile_id, session_id, turn_id, source, user_text,
                            segments, system_entries, file_attachments, created_at, updated_at,
                            status, error_text
                     FROM conversation_turns
                     ORDER BY updated_at DESC, turn_id DESC
                     LIMIT ?1",
                )
                .map_err(|e| format!("prepare load_conversation_turns failed: {e}"))?;
            let iter = stmt
                .query_map(params![limit as i64], map_row)
                .map_err(|e| format!("query load_conversation_turns failed: {e}"))?;
            for item in iter.flatten().flatten() {
                turns.push(item);
            }
        }

        turns.reverse();
        Ok(turns)
    }

    // ========================
    // Memory CRUD & Semantic Search
    // ========================

    #[allow(clippy::too_many_arguments)]
    pub fn create_memory(
        &self,
        content: &str,
        importance: i64,
        memory_type: &str,
        tags: &[String],
        metadata: &Value,
        source_ids: &[i64],
        decay_factor: f64,
    ) -> Result<i64, String> {
        let emb = compute_embedding(content);
        let emb_json =
            serde_json::to_string(&emb).map_err(|e| format!("serialize embedding failed: {e}"))?;
        let tags_json = serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string());
        let meta_json = serde_json::to_string(metadata).unwrap_or_else(|_| "{}".to_string());
        let src_json = serde_json::to_string(source_ids).unwrap_or_else(|_| "[]".to_string());
        let now = unix_now_f64();

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .conn
            .execute(
                "INSERT INTO memories
                 (content, importance, memory_type, tags, metadata, embedding,
                  decay_factor, created, updated, last_recalled, access_count, source_ids, last_decay)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?12)",
                params![
                    content,
                    importance.clamp(0, 10),
                    memory_type,
                    tags_json,
                    meta_json,
                    emb_json,
                    decay_factor,
                    now,
                    now,
                    now,
                    src_json,
                    now,
                ],
            )
            .map_err(|e| format!("create_memory failed: {e}"))?;
        let mid = guard.conn.last_insert_rowid();
        guard.emb_cache.insert(mid, emb);
        let _ = enforce_memory_cap_inner(&mut guard, &["milestone"]);
        Ok(mid)
    }

    pub fn get_memory(&self, id: i64) -> Result<Option<MemoryRecord>, String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .conn
            .query_row(
                "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                        memory_type, decay_factor, updated, access_count, source_ids
                 FROM memories WHERE id = ?1",
                params![id],
                row_to_memory,
            )
            .optional()
            .map_err(|e| format!("get_memory failed: {e}"))
    }

    pub fn update_memory(
        &self,
        id: i64,
        content: Option<&str>,
        importance: Option<i64>,
        memory_type: Option<&str>,
        tags: Option<&[String]>,
    ) -> Result<bool, String> {
        let existing = match self.get_memory(id)? {
            Some(m) => m,
            None => return Ok(false),
        };

        let new_content = content.unwrap_or(&existing.content);
        let new_importance = importance.unwrap_or(existing.importance).clamp(0, 10);
        let new_type = memory_type.unwrap_or(&existing.memory_type);
        let new_tags = tags.map(|t| t.to_vec()).unwrap_or(existing.tags);
        let tags_json = serde_json::to_string(&new_tags).unwrap_or_else(|_| "[]".to_string());
        let now = unix_now_f64();

        let new_emb = content.map(compute_embedding);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let rows = if let Some(ref emb) = new_emb {
            let emb_json = serde_json::to_string(emb).unwrap_or_else(|_| "[]".to_string());
            guard
                .conn
                .execute(
                    "UPDATE memories SET content = ?1, importance = ?2, memory_type = ?3,
                     tags = ?4, embedding = ?5, updated = ?6 WHERE id = ?7",
                    params![
                        new_content,
                        new_importance,
                        new_type,
                        tags_json,
                        emb_json,
                        now,
                        id
                    ],
                )
                .map_err(|e| format!("update_memory failed: {e}"))?
        } else {
            guard
                .conn
                .execute(
                    "UPDATE memories SET importance = ?1, memory_type = ?2,
                     tags = ?3, updated = ?4 WHERE id = ?5",
                    params![new_importance, new_type, tags_json, now, id],
                )
                .map_err(|e| format!("update_memory failed: {e}"))?
        };

        if rows > 0 {
            if let Some(emb) = new_emb {
                guard.emb_cache.insert(id, emb);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn delete_memory(&self, id: i64) -> Result<bool, String> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let rows = guard
            .conn
            .execute("DELETE FROM memories WHERE id = ?1", params![id])
            .map_err(|e| format!("delete_memory failed: {e}"))?;
        if rows > 0 {
            guard.emb_cache.remove(&id);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn list_memories(
        &self,
        page: usize,
        page_size: usize,
        memory_type: Option<&str>,
    ) -> Result<(Vec<MemoryRecord>, usize), String> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        let offset = (page - 1) * page_size;

        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (total, records) = if let Some(mtype) = memory_type.filter(|s| !s.trim().is_empty()) {
            let total: i64 = guard
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM memories WHERE memory_type = ?1",
                    params![mtype],
                    |r| r.get(0),
                )
                .map_err(|e| format!("count memories failed: {e}"))?;
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                            memory_type, decay_factor, updated, access_count, source_ids
                     FROM memories WHERE memory_type = ?1
                     ORDER BY created DESC LIMIT ?2 OFFSET ?3",
                )
                .map_err(|e| format!("prepare list_memories failed: {e}"))?;
            let rows: Vec<MemoryRecord> = stmt
                .query_map(params![mtype, page_size as i64, offset as i64], row_to_memory)
                .map_err(|e| format!("query list_memories failed: {e}"))?
                .filter_map(Result::ok)
                .collect();
            (total as usize, rows)
        } else {
            let total: i64 = guard
                .conn
                .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))
                .map_err(|e| format!("count memories failed: {e}"))?;
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                            memory_type, decay_factor, updated, access_count, source_ids
                     FROM memories ORDER BY created DESC LIMIT ?1 OFFSET ?2",
                )
                .map_err(|e| format!("prepare list_memories failed: {e}"))?;
            let rows: Vec<MemoryRecord> = stmt
                .query_map(params![page_size as i64, offset as i64], row_to_memory)
                .map_err(|e| format!("query list_memories failed: {e}"))?
                .filter_map(Result::ok)
                .collect();
            (total as usize, rows)
        };
        Ok((records, total))
    }

    /// Sparse-vector hybrid semantic retrieval matching `meapet/memory/db.py::search_memories`.
    pub fn search_memories(
        &self,
        query: &str,
        limit: usize,
        memory_type: Option<&str>,
    ) -> Result<Vec<MemoryRecord>, String> {
        let query_emb = compute_embedding(query);
        let now = unix_now_f64();

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        ensure_emb_cache(&mut guard);

        let candidates: Vec<MemoryRecord> = if let Some(mtype) =
            memory_type.filter(|s| !s.trim().is_empty())
        {
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                            memory_type, decay_factor, updated, access_count, source_ids
                     FROM memories WHERE memory_type = ?1",
                )
                .map_err(|e| format!("prepare search_memories failed: {e}"))?;
            let rows = stmt
                .query_map(params![mtype], row_to_memory)
                .map_err(|e| format!("query search_memories failed: {e}"))?
                .filter_map(Result::ok)
                .collect();
            rows
        } else {
            let mut stmt = guard
                .conn
                .prepare(
                    "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                            memory_type, decay_factor, updated, access_count, source_ids
                     FROM memories",
                )
                .map_err(|e| format!("prepare search_memories failed: {e}"))?;
            let rows = stmt
                .query_map([], row_to_memory)
                .map_err(|e| format!("query search_memories failed: {e}"))?
                .filter_map(Result::ok)
                .collect();
            rows
        };

        if candidates.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let selected: Vec<MemoryRecord> = if query_emb.is_empty() {
            let mut sorted = candidates;
            sorted.sort_by(|a, b| {
                b.importance.cmp(&a.importance).then_with(|| {
                    b.last_recalled
                        .unwrap_or(0.0)
                        .total_cmp(&a.last_recalled.unwrap_or(0.0))
                })
            });
            sorted.into_iter().take(limit).collect()
        } else {
            let mut scored: Vec<(f64, MemoryRecord)> = candidates
                .into_iter()
                .map(|rec| {
                    let stored_emb = guard
                        .emb_cache
                        .get(&rec.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let sim = cosine_similarity_sparse(&query_emb, stored_emb);
                    let ref_ts = rec.last_recalled.unwrap_or(rec.created);
                    let days_since = ((now - ref_ts) / 86_400.0).max(0.0);
                    let score = hybrid_score(sim, rec.importance, days_since, rec.decay_factor);
                    (score, rec)
                })
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            scored.into_iter().take(limit).map(|(_, r)| r).collect()
        };

        for rec in &selected {
            let _ = guard.conn.execute(
                "UPDATE memories SET last_recalled = ?1, access_count = access_count + 1 WHERE id = ?2",
                params![now, rec.id],
            );
        }

        Ok(selected)
    }

    // ========================
    // Lifecycle Maintenance (+ 30-day summarized chat cleanup)
    // ========================

    /// Runs full lifecycle maintenance:
    /// 1. Idempotent importance decay
    /// 2. Exact content deduplication
    /// 3. High-similarity consolidation (with contradiction guard)
    /// 4. Low-importance old memory pruning
    /// 5. **Legacy debt fix**: prune `chat_history` rows with `summarized = 1` older than
    ///    `summarized_retention_days` (default 30 days)
    /// 6. Total memory cap enforcement (`MAX_MEMORIES = 2000`)
    pub fn lifecycle_maintenance(
        &self,
        summarized_retention_days: f64,
    ) -> Result<MaintenanceReport, String> {
        let now = unix_now_f64();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        ensure_emb_cache(&mut guard);

        let mut report = MaintenanceReport {
            decayed: 0,
            deduplicated: 0,
            consolidated: 0,
            pruned_memories: 0,
            pruned_summarized_chats: 0,
            capped_memories: 0,
        };

        // 1. Decay
        {
            let mut stmt = guard
                .conn
                .prepare("SELECT id, importance, memory_type, last_recalled, last_decay, decay_factor FROM memories")
                .map_err(|e| format!("decay query failed: {e}"))?;
            let rows: Vec<(i64, i64, String, f64, f64, f64)> = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "fact".to_string()),
                        r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(5)?.unwrap_or(1.0),
                    ))
                })
                .map_err(|e| format!("decay map failed: {e}"))?
                .filter_map(Result::ok)
                .collect();

            for (id, imp, mtype, lr, ld, df) in rows {
                let reference = lr.max(ld);
                let days = (now - reference) / 86_400.0;
                if days >= DECAY_DAYS && df > 0.0 {
                    let ticks = (days / DECAY_DAYS) as i64;
                    if ticks > 0 {
                        let floor = if mtype == "summary" {
                            DECAY_FLOOR_SUMMARY
                        } else {
                            DECAY_FLOOR_FACT
                        };
                        let new_imp = (imp - ticks).max(floor);
                        if new_imp != imp {
                            let _ = guard.conn.execute(
                                "UPDATE memories SET importance = ?1, last_decay = ?2 WHERE id = ?3",
                                params![new_imp, now, id],
                            );
                            report.decayed += 1;
                        }
                    }
                }
            }
        }

        // 2. Exact deduplication
        let mut dup_ids = HashSet::new();
        {
            let rows: Vec<(i64, String)> = {
                let mut stmt = guard
                    .conn
                    .prepare("SELECT id, content FROM memories ORDER BY id")
                    .map_err(|e| format!("dedup query failed: {e}"))?;
                let res = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|e| format!("dedup map failed: {e}"))?
                    .filter_map(Result::ok)
                    .collect();
                res
            };
            let mut seen = HashSet::new();
            for (id, content) in rows {
                let hash = content_sha256_hex(&content);
                if !seen.insert(hash) {
                    dup_ids.insert(id);
                }
            }
            for &did in &dup_ids {
                let _ = guard
                    .conn
                    .execute("DELETE FROM memories WHERE id = ?1", params![did]);
                guard.emb_cache.remove(&did);
            }
            report.deduplicated = dup_ids.len();
        }

        // 3. Similarity consolidation (guarded against contradictions)
        {
            let all_mems: Vec<MemoryRecord> = {
                let mut stmt = guard
                    .conn
                    .prepare(
                        "SELECT id, content, importance, source, created, last_recalled, tags, metadata,
                                memory_type, decay_factor, updated, access_count, source_ids
                         FROM memories ORDER BY importance DESC LIMIT ?1",
                    )
                    .map_err(|e| format!("consolidation query failed: {e}"))?;
                let res = stmt
                    .query_map(params![MAX_CONSOLIDATION_MEMORIES as i64], row_to_memory)
                    .map_err(|e| format!("consolidation map failed: {e}"))?
                    .filter_map(Result::ok)
                    .collect();
                res
            };

            let mut merged_ids = HashSet::new();
            for i in 0..all_mems.len() {
                if merged_ids.contains(&all_mems[i].id) {
                    continue;
                }
                for j in (i + 1)..all_mems.len() {
                    if merged_ids.contains(&all_mems[j].id) {
                        continue;
                    }
                    let (a, b) = (&all_mems[i], &all_mems[j]);
                    if a.memory_type != b.memory_type {
                        continue;
                    }
                    let (Some(ea), Some(eb)) = (guard.emb_cache.get(&a.id), guard.emb_cache.get(&b.id))
                    else {
                        continue;
                    };
                    if cosine_similarity_sparse(ea, eb) < CONSOLIDATION_SIMILARITY {
                        continue;
                    }
                    if has_contradiction(&a.content, &b.content) {
                        continue;
                    }
                    let (target, victim) = if a.created >= b.created { (a, b) } else { (b, a) };
                    let mut tags: Vec<String> = target.tags.clone();
                    for t in &victim.tags {
                        if !tags.contains(t) {
                            tags.push(t.clone());
                        }
                    }
                    let merged_imp = target.importance.max(victim.importance);
                    let merged_access = target.access_count + victim.access_count;
                    let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".to_string());
                    let _ = guard.conn.execute(
                        "UPDATE memories SET tags = ?1, importance = ?2, access_count = ?3, updated = ?4 WHERE id = ?5",
                        params![tags_json, merged_imp, merged_access, now, target.id],
                    );
                    let _ = guard.conn.execute(
                        "UPDATE memories SET importance = 0, updated = ?1 WHERE id = ?2",
                        params![now, victim.id],
                    );
                    guard.emb_cache.remove(&victim.id);
                    merged_ids.insert(victim.id);
                    report.consolidated += 1;
                }
            }
        }

        // 4. Prune low-importance expired memories
        {
            let ids: Vec<i64> = {
                let mut stmt = guard
                    .conn
                    .prepare(
                        "SELECT id FROM memories
                         WHERE importance <= ?1
                           AND memory_type NOT IN ('summary', 'milestone')
                           AND (last_recalled IS NULL OR ?2 - last_recalled >= ?3)",
                    )
                    .map_err(|e| format!("prune query failed: {e}"))?;
                let res = stmt
                    .query_map(
                        params![PRUNE_IMPORTANCE_FLOOR, now, PRUNE_DAYS * 86_400.0],
                        |r| r.get(0),
                    )
                    .map_err(|e| format!("prune map failed: {e}"))?
                    .filter_map(Result::ok)
                    .collect();
                res
            };
            for id in ids {
                let _ = guard
                    .conn
                    .execute("DELETE FROM memories WHERE id = ?1", params![id]);
                guard.emb_cache.remove(&id);
                report.pruned_memories += 1;
            }
        }

        // 5. Prune `chat_history` rows with `summarized = 1` older than retention days (default 30d)
        let cutoff = now - summarized_retention_days.max(0.0) * 86_400.0;
        let pruned_chats = guard
            .conn
            .execute(
                "DELETE FROM chat_history WHERE summarized = 1 AND timestamp < ?1",
                params![cutoff],
            )
            .map_err(|e| format!("prune summarized chat_history failed: {e}"))?;
        report.pruned_summarized_chats = pruned_chats;

        // 6. Enforce MAX_MEMORIES cap
        report.capped_memories = enforce_memory_cap_inner(&mut guard, &["summary", "milestone"]);

        Ok(report)
    }

    // ========================
    // Context Prompt Builder & Reset
    // ========================

    pub fn build_context_prompt(&self, current_query: &str) -> Result<String, String> {
        let aff = self.get_affection();
        let tier = affection_tier_for(aff);
        let mood = self.get_mood();
        let total_chats = self.get_state("total_chats", "0");
        let days = self.get_state("total_days", "0");
        let master_name = self.get_state("master_name", "主人");
        let nickname = self.get_state("nickname", "");

        let mut lines = vec![
            "## 与主人的关系".to_string(),
            format!("- 好感度：{aff}/100（{}）", tier.label),
            format!("- 关系描述：{}", tier.description),
            format!("- 当前心情：{mood}"),
        ];
        if !nickname.is_empty() {
            lines.push(format!("- 主人对你的昵称：{nickname}"));
        }
        lines.push(format!("- 相识天数：{days}天，共对话{total_chats}次"));

        let relevant = self.search_memories(current_query, 7, None)?;
        if !relevant.is_empty() {
            lines.push(String::new());
            lines.push("## 你记得的事情".to_string());
            for m in &relevant {
                let tag_str = if m.tags.is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", m.tags.join(", "))
                };
                lines.push(format!("- {tag_str}{}", m.content));
            }
        }

        let recent = self.get_recent_chats(8, true)?;
        if !recent.is_empty() {
            lines.push(String::new());
            lines.push("## 最近对话（参考语境）".to_string());
            for chat in &recent {
                let snippet: String = chat.content.chars().take(80).collect();
                if chat.role == "user" {
                    lines.push(format!("主人（{master_name}）：{snippet}"));
                } else {
                    lines.push(format!("你：{snippet}"));
                }
            }
        }
        Ok(lines.join("\n"))
    }

    /// Clears all local memories, chat history, events, and timelines (Direct mode clear).
    pub fn reset_all(&self) -> Result<(), String> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .conn
            .execute_batch(
                "DELETE FROM chat_history;
                 DELETE FROM mea_state;
                 DELETE FROM events;
                 DELETE FROM memories;
                 DELETE FROM conversation_turns;",
            )
            .map_err(|e| format!("reset_all failed: {e}"))?;
        guard.emb_cache.clear();
        guard.emb_cache_loaded = true;
        ensure_defaults(&guard.conn)?;
        Ok(())
    }
}

fn read_existing_schema_version(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT version FROM memory_schema_version ORDER BY version DESC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn init_tables(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_schema_version (
            version INTEGER PRIMARY KEY,
            applied_at REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            mood TEXT DEFAULT 'neutral',
            timestamp REAL NOT NULL,
            summarized INTEGER DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS mea_state (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS master_info (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            event_type TEXT NOT NULL,
            description TEXT NOT NULL,
            data TEXT DEFAULT '{}',
            timestamp REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS memories (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            content TEXT NOT NULL,
            importance INTEGER DEFAULT 1,
            source TEXT DEFAULT '',
            created REAL NOT NULL,
            last_recalled REAL,
            tags TEXT DEFAULT '[]',
            metadata TEXT DEFAULT '{}',
            memory_type TEXT DEFAULT 'fact',
            embedding TEXT DEFAULT '',
            decay_factor REAL DEFAULT 1.0,
            updated REAL DEFAULT 0,
            access_count INTEGER DEFAULT 1,
            source_ids TEXT DEFAULT '[]',
            last_decay REAL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS conversation_turns (
            mode TEXT NOT NULL,
            profile_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            turn_id TEXT NOT NULL,
            source TEXT NOT NULL,
            user_text TEXT NOT NULL DEFAULT '',
            segments TEXT NOT NULL DEFAULT '[]',
            system_entries TEXT NOT NULL DEFAULT '[]',
            file_attachments TEXT NOT NULL DEFAULT '[]',
            created_at REAL NOT NULL,
            updated_at REAL NOT NULL,
            status TEXT NOT NULL,
            error_text TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (mode, profile_id, session_id, turn_id)
        );
        CREATE INDEX IF NOT EXISTS idx_conversation_turns_recent
        ON conversation_turns (mode, profile_id, session_id, updated_at DESC);",
    )
    .map_err(|e| format!("init_tables failed: {e}"))
}

fn migrate_schema(conn: &Connection) -> Result<(), String> {
    let current = read_existing_schema_version(conn);
    if current >= SCHEMA_VERSION {
        return Ok(());
    }

    if current < 1 {
        let cols = [
            ("tags", "TEXT DEFAULT '[]'"),
            ("metadata", "TEXT DEFAULT '{}'"),
            ("memory_type", "TEXT DEFAULT 'fact'"),
            ("embedding", "TEXT DEFAULT ''"),
            ("decay_factor", "REAL DEFAULT 1.0"),
            ("updated", "REAL DEFAULT 0"),
            ("access_count", "INTEGER DEFAULT 1"),
            ("source_ids", "TEXT DEFAULT '[]'"),
        ];
        for (col, ty) in cols {
            let _ = conn.execute(&format!("ALTER TABLE memories ADD COLUMN {col} {ty}"), []);
        }
    }
    if current < 2 {
        let _ = conn.execute(
            "ALTER TABLE chat_history ADD COLUMN summarized INTEGER DEFAULT 0",
            [],
        );
    }
    if current < 3 {
        let _ = conn.execute(
            "ALTER TABLE memories ADD COLUMN last_decay REAL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "UPDATE memories SET last_decay = COALESCE(last_recalled, created) WHERE last_decay IS NULL OR last_decay = 0",
            [],
        );
    }
    if current < 5 {
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare("SELECT id, content FROM memories")
                .map_err(|e| format!("v5 migration query failed: {e}"))?;
            let res = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| format!("v5 migration map failed: {e}"))?
                .filter_map(Result::ok)
                .collect();
            res
        };
        for (id, content) in rows {
            let emb_json =
                serde_json::to_string(&compute_embedding(&content)).unwrap_or_else(|_| "[]".into());
            let _ = conn.execute(
                "UPDATE memories SET embedding = ?1 WHERE id = ?2",
                params![emb_json, id],
            );
        }
    }
    if current < 6 {
        let _ = conn.execute(
            "ALTER TABLE conversation_turns ADD COLUMN file_attachments TEXT NOT NULL DEFAULT '[]'",
            [],
        );
    }

    // Backfill any missing embeddings
    let missing: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, content FROM memories WHERE embedding IS NULL OR embedding = ''")
            .map_err(|e| format!("backfill query failed: {e}"))?;
        let res = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| format!("backfill map failed: {e}"))?
            .filter_map(Result::ok)
            .collect();
        res
    };
    for (id, content) in missing {
        let emb_json =
            serde_json::to_string(&compute_embedding(&content)).unwrap_or_else(|_| "[]".into());
        let _ = conn.execute(
            "UPDATE memories SET embedding = ?1 WHERE id = ?2",
            params![emb_json, id],
        );
    }

    conn.execute(
        "INSERT OR REPLACE INTO memory_schema_version (version, applied_at) VALUES (?1, ?2)",
        params![SCHEMA_VERSION, unix_now_f64()],
    )
    .map_err(|e| format!("record schema version failed: {e}"))?;

    Ok(())
}

fn ensure_defaults(conn: &Connection) -> Result<(), String> {
    let now = unix_now_f64().to_string();
    let defaults = [
        ("affection", "5"),
        ("mood", "平静"),
        ("mood_updated", now.as_str()),
        ("last_chat", now.as_str()),
        ("total_chats", "0"),
        ("total_days", "0"),
        ("first_met", now.as_str()),
        ("nickname", ""),
        ("master_name", "主人"),
        ("messages_since_summary", "0"),
    ];
    for (k, v) in defaults {
        conn.execute(
            "INSERT OR IGNORE INTO mea_state (key, value) VALUES (?1, ?2)",
            params![k, v],
        )
        .map_err(|e| format!("ensure_defaults failed: {e}"))?;
    }
    Ok(())
}

fn get_state_conn(conn: &Connection, key: &str, default: &str) -> String {
    conn.query_row("SELECT value FROM mea_state WHERE key = ?1", params![key], |r| {
        r.get::<_, String>(0)
    })
    .unwrap_or_else(|_| default.to_string())
}

fn set_state_conn(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO mea_state (key, value) VALUES (?1, ?2)",
        params![key, value],
    )
    .map_err(|e| format!("set_state failed: {e}"))?;
    Ok(())
}

fn ensure_emb_cache(inner: &mut DbInner) {
    if inner.emb_cache_loaded {
        return;
    }
    if let Ok(mut stmt) = inner.conn.prepare("SELECT id, embedding FROM memories") {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))) {
            for (id, emb_opt) in rows.flatten() {
                if let Some(emb_str) = emb_opt.filter(|s| !s.is_empty()) {
                    if let Ok(parsed) = serde_json::from_str::<Vec<(usize, f64)>>(&emb_str) {
                        inner.emb_cache.insert(id, parsed);
                    }
                }
            }
        }
    }
    inner.emb_cache_loaded = true;
}

fn enforce_memory_cap_inner(inner: &mut DbInner, avoid_types: &[&str]) -> usize {
    let total: i64 = inner
        .conn
        .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))
        .unwrap_or(0);
    if (total as usize) <= MAX_MEMORIES {
        return 0;
    }
    let excess = (total as usize - MAX_MEMORIES) as i64;
    let avoid_clause = if avoid_types.is_empty() {
        String::new()
    } else {
        let quoted: Vec<String> = avoid_types.iter().map(|t| format!("'{t}'")).collect();
        format!("AND memory_type NOT IN ({})", quoted.join(", "))
    };
    let sql = format!(
        "SELECT id FROM memories WHERE importance <= 2 {avoid_clause} ORDER BY importance ASC, last_recalled ASC, id ASC LIMIT ?1"
    );
    let ids: Vec<i64> = inner
        .conn
        .prepare(&sql)
        .and_then(|mut stmt| {
            let rows = stmt
                .query_map(params![excess], |r| r.get(0))?
                .filter_map(Result::ok)
                .collect();
            Ok(rows)
        })
        .unwrap_or_default();

    for &mid in &ids {
        let _ = inner
            .conn
            .execute("DELETE FROM memories WHERE id = ?1", params![mid]);
        inner.emb_cache.remove(&mid);
    }
    ids.len()
}

fn row_to_memory(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecord> {
    let tags_raw: String = row.get::<_, Option<String>>(6)?.unwrap_or_else(|| "[]".into());
    let meta_raw: String = row.get::<_, Option<String>>(7)?.unwrap_or_else(|| "{}".into());
    let src_raw: String = row.get::<_, Option<String>>(12)?.unwrap_or_else(|| "[]".into());
    Ok(MemoryRecord {
        id: row.get(0)?,
        content: row.get(1)?,
        importance: row.get::<_, Option<i64>>(2)?.unwrap_or(1),
        source: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        created: row.get(4)?,
        last_recalled: row.get(5)?,
        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
        metadata: serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({})),
        memory_type: row
            .get::<_, Option<String>>(8)?
            .unwrap_or_else(|| "fact".to_string()),
        decay_factor: row.get::<_, Option<f64>>(9)?.unwrap_or(1.0),
        updated: row.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
        access_count: row.get::<_, Option<i64>>(11)?.unwrap_or(1),
        source_ids: serde_json::from_str(&src_raw).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db_path(name: &str) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("meapet_mem_test_{name}_{ts}"));
        fs::create_dir_all(&dir).unwrap();
        dir.join("mea_memory.db")
    }

    #[test]
    fn schema_v6_backup_before_upgrade_and_direct_open() {
        let db_path = temp_db_path("upgrade_bak");
        // Seed a legacy v4 DB
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE memory_schema_version (version INTEGER PRIMARY KEY, applied_at REAL NOT NULL);
                 INSERT INTO memory_schema_version (version, applied_at) VALUES (4, 1700000000.0);
                 CREATE TABLE memories (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    content TEXT NOT NULL,
                    importance INTEGER DEFAULT 1,
                    source TEXT DEFAULT '',
                    created REAL NOT NULL,
                    last_recalled REAL,
                    tags TEXT DEFAULT '[]',
                    metadata TEXT DEFAULT '{}',
                    memory_type TEXT DEFAULT 'fact',
                    embedding TEXT DEFAULT '',
                    decay_factor REAL DEFAULT 1.0,
                    updated REAL DEFAULT 0,
                    access_count INTEGER DEFAULT 1,
                    source_ids TEXT DEFAULT '[]',
                    last_decay REAL DEFAULT 0
                 );
                 INSERT INTO memories (content, importance, created) VALUES ('旧版记忆：主人喜欢抹茶', 4, 1700000000.0);",
            )
            .unwrap();
        }

        let store = MemoryStore::open(&db_path).expect("upgrade from v4 to v6");
        assert_eq!(store.schema_version(), SCHEMA_VERSION);
        let bak = store.backup_created().expect("must create .bak.<ts> before upgrade");
        assert!(bak.exists());
        assert!(bak.file_name().unwrap().to_str().unwrap().starts_with("mea_memory.db.bak."));

        // Recomputed embedding makes legacy memory immediately searchable
        let found = store.search_memories("抹茶", 5, None).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].content.contains("抹茶"));

        // Re-opening an already-v6 DB does NOT create another backup
        drop(store);
        let store2 = MemoryStore::open(&db_path).expect("direct open v6");
        assert!(store2.backup_created().is_none());

        let _ = fs::remove_dir_all(db_path.parent().unwrap());
    }

    #[test]
    fn opens_copy_of_real_legacy_db_read_only_fixture() {
        let legacy = Path::new(r"d:\githb\mea-pet-public\mea_memory.db");
        if !legacy.exists() {
            return;
        }
        let copy_path = temp_db_path("legacy_copy");
        fs::copy(legacy, &copy_path).unwrap();
        let store = MemoryStore::open(&copy_path).expect("open copied legacy db");
        assert_eq!(store.schema_version(), SCHEMA_VERSION);
        let diag = store.diagnostics();
        assert_eq!(diag.schema_version, SCHEMA_VERSION);
        let _ = fs::remove_dir_all(copy_path.parent().unwrap());
    }

    #[test]
    fn affection_seven_tiers_and_daily_cap_15() {
        let store = MemoryStore::open_in_memory().unwrap();
        assert_eq!(store.get_affection(), 5);
        assert_eq!(store.get_affection_tier().label, "陌生人");

        // +5 -> 10 ("认识") triggers milestone upgrade
        let msg = store.add_affection(5).unwrap();
        assert_eq!(store.get_affection(), 10);
        assert_eq!(store.get_affection_tier().label, "认识");
        assert!(msg.is_some());

        // Add 20 more today -> capped at daily limit 15 total (5 already + 10 = 15, total affection 20)
        let _ = store.add_affection(20).unwrap();
        assert_eq!(store.get_affection(), 20);
        // Further additions today are ignored
        let _ = store.add_affection(5).unwrap();
        assert_eq!(store.get_affection(), 20);

        // Verify all 7 tier thresholds
        assert_eq!(affection_tier_for(0).label, "陌生人");
        assert_eq!(affection_tier_for(10).label, "认识");
        assert_eq!(affection_tier_for(30).label, "熟人");
        assert_eq!(affection_tier_for(50).label, "朋友");
        assert_eq!(affection_tier_for(70).label, "好朋友");
        assert_eq!(affection_tier_for(85).label, "亲密");
        assert_eq!(affection_tier_for(95).label, "挚友");
    }

    #[test]
    fn conversation_turns_privacy_and_retention_trimming() {
        let store = MemoryStore::open_in_memory().unwrap();
        let key = ConversationKey::new("direct", "default", "sess-1");
        for i in 1..=7 {
            let turn = TurnTranscript {
                conversation_key: key.clone(),
                turn_id: format!("turn-{i}"),
                source: "panel".to_string(),
                user_text: format!("消息 {i}"),
                segments: vec![ReplySegment::new(
                    format!("回复 {i}"),
                    format!("回复 {i}"),
                    "zh-CN",
                    "happy",
                    "",
                    0,
                )],
                system_entries: vec![],
                file_attachments: vec![FileAttachmentMeta {
                    file_name: "notes.txt".to_string(),
                    sha256: "deadbeef".to_string(),
                }],
                created_at: 1700000000.0 + i as f64,
                updated_at: 1700000000.0 + i as f64,
                status: TurnStatus::Complete,
                error_text: String::new(),
            };
            store.save_conversation_turn(&turn, 5).unwrap();
        }
        let turns = store.load_conversation_turns(Some(&key), 20).unwrap();
        assert_eq!(turns.len(), 5);
        assert_eq!(turns[0].turn_id, "turn-3");
        assert_eq!(turns[4].turn_id, "turn-7");
        assert_eq!(turns[4].file_attachments.len(), 1);
        assert_eq!(turns[4].file_attachments[0].file_name, "notes.txt");
        assert_eq!(turns[4].file_attachments[0].sha256, "deadbeef");
    }

    #[test]
    fn lifecycle_maintenance_prunes_old_summarized_chat_history() {
        let store = MemoryStore::open_in_memory().unwrap();
        let now = unix_now_f64();
        let old_ts = now - 45.0 * 86_400.0; // 45 days ago
        {
            let guard = store.inner.lock().unwrap();
            // Old summarized row -> MUST be pruned
            guard
                .conn
                .execute(
                    "INSERT INTO chat_history (role, content, mood, timestamp, summarized) VALUES ('user', 'old summarized', 'neutral', ?1, 1)",
                    params![old_ts],
                )
                .unwrap();
            // Old unsummarized row -> MUST be kept
            guard
                .conn
                .execute(
                    "INSERT INTO chat_history (role, content, mood, timestamp, summarized) VALUES ('user', 'old unsummarized', 'neutral', ?1, 0)",
                    params![old_ts],
                )
                .unwrap();
            // Recent summarized row -> MUST be kept
            guard
                .conn
                .execute(
                    "INSERT INTO chat_history (role, content, mood, timestamp, summarized) VALUES ('user', 'recent summarized', 'neutral', ?1, 1)",
                    params![now - 5.0 * 86_400.0],
                )
                .unwrap();
        }

        let report = store
            .lifecycle_maintenance(SUMMARIZED_CHAT_RETENTION_DAYS)
            .unwrap();
        assert_eq!(report.pruned_summarized_chats, 1);
        let remaining = store.get_recent_chats(10, false).unwrap();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|c| c.content != "old summarized"));
    }

    #[test]
    fn memory_crud_and_semantic_search() {
        let store = MemoryStore::open_in_memory().unwrap();
        let id1 = store
            .create_memory(
                "主人最喜欢喝冰美式和抹茶拿铁",
                4,
                "fact",
                &["drink".to_string()],
                &serde_json::json!({}),
                &[],
                1.0,
            )
            .unwrap();
        let id2 = store
            .create_memory(
                "明天要给项目写 Rust 单元测试",
                3,
                "fact",
                &["work".to_string()],
                &serde_json::json!({}),
                &[],
                1.0,
            )
            .unwrap();

        let (list, total) = store.list_memories(1, 10, None).unwrap();
        assert_eq!(total, 2);
        assert_eq!(list.len(), 2);

        let hits = store.search_memories("喝什么抹茶", 1, None).unwrap();
        assert_eq!(hits[0].id, id1);

        assert!(store
            .update_memory(id2, Some("明天要给项目写完整集成测试"), Some(5), None, None)
            .unwrap());
        let updated = store.get_memory(id2).unwrap().unwrap();
        assert_eq!(updated.importance, 5);
        assert!(updated.content.contains("集成测试"));

        assert!(store.delete_memory(id1).unwrap());
        let (_, total_after) = store.list_memories(1, 10, None).unwrap();
        assert_eq!(total_after, 1);
    }
}
