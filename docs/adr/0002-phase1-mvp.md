# ADR 0002: Phase 1 MVP Implementation & Verification Record

- **Status**: Accepted / Verified (Windows x64)
- **Date**: 2026-12-26
- **Verified Baseline Commit**: `8127c52` (`main`)
- **Builds Upon**: [`0001-phase0-poc.md`](0001-phase0-poc.md) (Phase 0 frozen dual-process shell, optional Live2D, headless core isolation, and honest `--doctor` conventions)

---

## 1. Scope Delivered

Phase 1 MVP closes the full end-to-end desktop pet loop across **15 workspace members** (10 strictly headless core crates + 5 platform/shell crates & apps):

| Stage | Crates / Apps | Key Deliverables |
|---|---|---|
| **Stage 1A — Headless Foundation** | `meapet-protocol`, `meapet-config`, `meapet-memory`, `meapet-conversation` | 5-field `ReplySegment` + BCP-47 normalization + unified 4-tool `CapabilityRegistry`; `ConfigV2` (`schema_version = 2`), `$ENV_VAR` resolver (never expands secrets on save), lossless v1 → v2 migrator (`config.v1.bak.json`); SQLite Schema v6 compatibility + auto-backup `mea_memory.db.bak.<ts>` + 2048-dim rolling hash + `jieba-rs` sparse retrieval + 7-tier affection (`0/10/30/50/70/85/95`, daily cap `15`) + metadata-only `file_attachments` + 30-day summarized history cleanup; `<MEAPET_SEGMENT>` & legacy `<MEA_PET_SEGMENT>` streaming parser + `SentenceBuffer` + single `CancellationToken`/`GenerationGuard` + TTS-failure immediate text-only fallback. |
| **Stage 1B — Backends & TTS** | `meapet-direct`, `meapet-agent`, `meapet-mcp`, `meapet-tts` | Direct streaming LLM clients (OpenAI Chat SSE, OpenAI Responses SSE, Anthropic Messages SSE, Ollama NDJSON); Agent Link v1 bidirectional WebSocket client (`control.hello`/`ready`, `tools.snapshot`, idempotent `tool.call`, `chat.*`, reconnect + turn replay); Companion MCP Streamable HTTP server (unified 4 tools, concrete IP literals, `127.0.0.1` default, single-IP allowlist, `Host`/`Origin` checks, constant-time Bearer `>= 32` chars, rate limit, body cap, TLS + `WebPkiClientVerifier` mTLS); MiMo cloud TTS + unified `TtsRouter`. |
| **Stage 1C — Runtime & Dual Shell** | `meapet-core`, `meapet-pet-window`, `apps/meapet-desktop`, `apps/meapet-panel` | `AppRuntime` + `RuntimeEvent` broadcast bus + unified `--doctor --doctor-format json`; `PetControlHandle`/`PetWindowHooks` host integration; `meapet-desktop` (`--doctor`, `--headless`, GUI with native Win32 tray + Ink-Sakura Night premultiplied transparent bubble + `--exit-after-ms`); upgraded 4-tab zero-`node_modules` Tauri v2 `meapet-panel` (Chat Timeline, Memory CRUD, ConfigV2 Wizard, Diagnostics & Controls, `meapet://runtime-event` bridge, Chinese IME guards). |

---

## 2. Key Architectural Decisions Locked in Phase 1

1. **Dual-Tag Wire Compatibility**: `meapet-conversation` parses both `<MEAPET_SEGMENT>` / `<MEAPET_DONE />` (spec) and legacy `<MEA_PET_SEGMENT>` / `<MEA_PET_DONE />` without forcing breaking prompt migrations.
2. **Rustls `aws_lc_rs` Provider**: `meapet-agent` and `meapet-mcp` configure `rustls 0.23` explicitly with `aws_lc_rs::default_provider()` (`WebPkiClientVerifier::builder_with_provider`), keeping strict `-D warnings` clean and enabling real CA-verified mTLS.
3. **Single-Token Turn Isolation**: Every turn's LLM stream, segmented presentation queue, TTS synthesis, audio playback, and bubble updates share a single `CancellationToken` / `GenerationGuard`, preventing late audio/bubble bleed-through across cancelled or superseded turns.
4. **Secret & Privacy Boundaries**: `$ENV_VAR` / `${ENV_VAR}` placeholders are resolved only in memory and preserved verbatim when saving `config.json`; `meapet_capture_screen` is registered in `CapabilityRegistry` with a safe default denial until Phase 2 `meapet-vision` implements zero-disk in-memory capture.

---

## 3. Verified Measurements (`8127c52`, Windows x64)

### 3.1 Automated Suite & Static Audits
- `cargo test --workspace --locked`: **107 passed, 0 failed, 0 ignored**.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: **0 warnings**.
- `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`: **0 warnings**.
- `cargo tree -p <crate> --edges normal` across all 10 headless core crates: **0** `winit`/`tauri`/`wry`/`tao`/`webview2`/`meapet-live2d-sys`/`meapet-layer-shell`/`gtk`/`webkit2gtk` dependencies.

### 3.2 Windows Release Artifacts

| Binary | Configuration | Size |
|---|---|---|
| `meapet-desktop.exe` | Default (PNG/WebP + full Phase 1 runtime, tray, bubble, IPC) | **`18,485,760` B (`17.629 MiB`)** |
| `meapet-desktop.exe` | `--features live2d` (static Cubism Core 5-r.5) | **`18,920,448` B (`18.044 MiB`)** |
| `meapet-panel.exe` | 4-tab Tauri v2 static UI (zero `node_modules`) | **`9,239,040` B (`8.811 MiB`)** |
| `meapet-pet-window.exe` | Default standalone pet window | **`1,537,024` B (`1.466 MiB`)** |
| `gate4_tts_poc.exe` | TTS + Audio diagnostic/smoke binary | **`2,595,840` B (`2.476 MiB`)** |

### 3.3 Release End-to-End Verification

| Scenario | Measured Output | Status |
|---|---|---|
| `--doctor --doctor-format json` (clean temp dir) | `overall_ready=false`, `backend.state="missing_api_key"`, `memory.schema_version=6`, WASAPI `ready`, honest TTS engine states, zero secrets | **PASS** |
| `--doctor` (temp copies of legacy `config.example.json` + `mea_memory.db`) | Auto-created `config.v1.bak.json`, `$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN` preserved unexpanded, `mode=agent`, `schema_version=6` | **PASS** |
| Headless dual-process IPC (`meapet-desktop --headless` ↔ `meapet-panel --smoke-test`, 25× Ping) | `p50=0.020 ms`, `p95=0.036 ms`, `max=0.240 ms`, `chinese_text_preserved=true`, exit `0`, `0` orphans | **PASS** |
| Live GUI Static Sprite (`meapet-desktop --sprite mea01A_001.webp --width 240`, tray + bubble + IPC) | **`WS=18.20 MiB`** (< 40 MiB), `Private=5.32 MiB`, **`idle_cpu=0.0%`** (< 2%), 25× IPC `p50=0.018 ms / p95=0.029 ms / max=0.408 ms`, `chinese_text_preserved=true`, exit `0`, `0` orphans | **PASS** |
| Live GUI Live2D (`meapet-desktop --features live2d --live2d mea.model3.json --width 360 --fps 30`) | `canvas=5000×7000`, `size=360×504`, `startup=2500 ms`, `WS=374.11 MiB`, 10× IPC `p50=0.018 ms / p95=0.266 ms`, `live2d motion started: Idle:0`, `0` orphans | **PASS** |

---

## 4. Explicitly Unverified Boundaries (Carry-Over to Phase 2)

1. **Linux / WSL2 Phase 1 Re-Verification**: WSL2 Ubuntu lacked a persistent `rustc`/`cargo` toolchain during this run, so the newly added Phase 1 crates and live Wayland `meapet-layer-shell` speech bubble surface mounting have not yet been compiled/run on Linux.
2. **External Paid Cloud APIs**: Direct LLM (4 protocols), Agent Link v1, Companion MCP (mTLS), and MiMo TTS were verified end-to-end against local mock HTTP/HTTPS/WS/mTLS servers, not live external billed API keys.
3. **Physical-Keyboard IME Candidate Selection**: Automated UTF-8 IPC and composition-guard logic passed; manual typing on Microsoft Pinyin / `fcitx5` / `ibus` remains to be spot-checked.
4. **Real Screen Capture**: `meapet_capture_screen` returns a controlled privacy refusal pending Phase 2 `meapet-vision`.
