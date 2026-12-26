# ADR 0003 — Phase 2 Ecosystem Completion & Whole-Project Audit

- **Status**: Accepted / Verified on Windows x64 (2026-12-26)
- **Baseline**: Built on top of Phase 1 MVP (`f97fa90`, archived in [`0002-phase1-mvp.md`](0002-phase1-mvp.md))
- **Workspace Scale**: 18 Rust workspace crates/apps (13 strictly headless core crates + 5 platform/shell crates & apps)

---

## 1. Phase 2 Deliverables

### 1.1 Extended Schema & Lossless Migration (`crates/meapet-config`)

- Added [`crates/meapet-config/src/phase2.rs`](../../crates/meapet-config/src/phase2.rs) defining first-class `VisionConfig`, `VoiceInputConfig`, `VoiceVadConfig`, `WakeWordConfig`, and full `OneBotConfig` (`forward_ws`, `reverse_ws`, `http_api`, `http_post`, `hub`, `allow`, `queue`).
- Extended `AgentConfig` with `model`, `session_key`, `remote_session_id`, and `identity_path`; `ensure_runtime_ids()` now auto-generates an installation-local OpenClaw `session_key` when empty.
- Extended `ConfigV2::redacted()` to mask `vision.api_key` and all 6 OneBot access/push tokens while preserving `$ENV_VAR` / `${ENV_VAR}` placeholders verbatim.
- Extended [`crates/meapet-config/src/migrate.rs`](../../crates/meapet-config/src/migrate.rs) so v1 → v2 migration carries over `vision`, `watcher`, `voice_input`, `onebot`, and new `llm.agent.*` fields without expanding secrets.

### 1.2 Native Hermes & OpenClaw Agent Backends (`crates/meapet-agent`)

- **Hermes TUI Gateway** ([`crates/meapet-agent/src/hermes.rs`](../../crates/meapet-agent/src/hermes.rs)): Native JSON-RPC 2.0 over WebSocket (`/api/ws?token=...`), `gateway.ready` gate, `session.create` / `session.resume` with `remote_session_id` persistence (4007 fallback), `image.attach_bytes`, `prompt.submit`, `message.delta`/`complete` streaming + tail reconciliation, `tool.*` safe status events, safe refusal (`session.interrupt`) on interactive `approval/clarify/secret/sudo.request`, and disconnect recovery via pre-submit `session.history` baseline without double-submitting `prompt.submit`.
- **OpenClaw Gateway v4** ([`crates/meapet-agent/src/openclaw.rs`](../../crates/meapet-agent/src/openclaw.rs)): Persistent Ed25519 device identity (`aws-lc-rs`, `device_id = sha256(raw_pubkey).hex()`, `0o600` on Unix), exact `build_device_auth_payload_v3`, challenge-response v4 handshake (`connect.challenge` → `connect` → `hello-ok`), local `policy.maxPayload` enforcement, idempotent `chat.send` (`idempotencyKey = turn_id`), `chat.abort`, and reconnect + `chat.history` reconciliation.
- **Unified `AgentBackend`** ([`crates/meapet-agent/src/lib.rs`](../../crates/meapet-agent/src/lib.rs)): Single dispatch handle over `AgentLink` | `Hermes` | `OpenClaw` with shared `build_ws_tls_connector`.

### 1.3 Privacy-First In-Memory Vision (`crates/meapet-vision`, NEW)

- `policy.rs`: `VisionMode` (`Disabled` / `Inherit` / `Relay`), `resolve_vision_route()` (forbids `relay` in Agent mode; enforces `allow_cloud` for non-local targets).
- `consent.rs`: `ConsentBroker` with strict per-shot single-use lock (never caches session approval), timeout → deny, and concurrent `request_id` coalescing for both async and sync-blocking callers (`request_consent_blocking`).
- `capture.rs`: Strictly in-memory PNG capture — Win32 GDI `BitBlt`/`GetDIBits` + `EnumWindows` on Windows, `grim -t png -` stdout pipe on Linux Wayland, zero disk writes, `Debug` redacts pixel/base64 bytes.
- `relay.rs` & `observation.rs`: Dedicated Ollama/MiMo vision relay returning bounded `VisionObservation` JSON.

### 1.4 Voice Input Foundation (`crates/meapet-voice`, NEW)

- `vad.rs`: 512-sample window `VadSegmenter` coupled with `meapet_audio::EchoGate` (drop-frame + reset invariant preventing self-playback echo), dynamic `SherpaSileroVadBackend` (`sherpa-onnx-c-api`) + deterministic `EnergyVadBackend`.
- `kws.rs`: Variant-grouped `find_kws_model_files()` preventing multi-epoch ONNX mix-ups and preferring `int8` variants, `KwsEchoFilter`, and honest `probe_kws_status()`.
- `ptt.rs`: `parse_hotkey` + `hotkey_is_safe` (rejects modifier-less bare keys), Win32 `RegisterHotKey` + 40 ms `GetAsyncKeyState` polling with zero `WH_KEYBOARD_LL`.
- `lib.rs`: `cpal` input device probing + `VoiceDoctorReport`.

### 1.5 OneBot v11 Channel & Bidirectional Hub (`crates/meapet-onebot`, NEW)

- `protocol.rs`: Pure zero-I/O CQ codec with exact unescape order (`&#91;`/`&#93;`/`&#44;` before `&amp;`), 3-form `normalize_message`, SSRF-safe placeholders (`[图片]`/`[语音]`), `is_api_response`, defensive `parse_incoming_message`, and privacy-locked `summarize_event`.
- `validation.rs`: Fail-closed non-loopback checks, `(host, port, path)` route collision detection, `hub.push_urls` scheme validation, and exact 17-action `HUB_ALLOWED_ACTIONS` allowlist (`retcode = 103` for admin actions).
- `transport.rs` & `lib.rs`: Constant-time `verify_onebot_auth`, `SenderRegistry`, `HttpApiSender` (404/405 fallback), `WsSessionSender` (echo + SnowLuma no-echo fallback + fail-all-pending on close), all 4 OneBot v11 transports (`forward_ws`, `reverse_ws`, `http_api`, `http_post`) + Hub (`ws` + `http` + bounded `push_urls` + quick-op `reply`), 8 MiB body cap, broadcast-before-filter ordering, and serial `PendingTurn` queue.

### 1.6 Core, Desktop & Panel Integration

- `crates/meapet-core`: Unified `AgentBackend` (`agent_link`/`hermes`/`openclaw`, keeping Companion MCP running for Hermes/OpenClaw while skipping for `agent_link`), `VisionService` wired into `meapet_capture_screen`, `EchoGate` + `probe_voice_doctor`, `OneBotService` lifecycle + 200 ms turn poller delivering finalized text replies immediately before TTS, `"***"` secret preservation across all Phase 2 fields in `SaveConfig`, and extended `DoctorReport` (`vision`, `voice`, `onebot`).
- `apps/meapet-desktop`: Native Win32 `MessageBoxW` per-shot `Win32ConsentPrompter` (`MB_DEFBUTTON2` default-deny) in GUI mode; headless remains `AlwaysDenyPrompter`; `#[cfg(target_os = "linux")]` Wayland `meapet-layer-shell` overlay bubble hook in `bubble.rs`.
- `apps/meapet-panel`: Extended ConfigV2 wizard with Agent protocol selector (`agent_link`/`hermes`/`openclaw`), OpenClaw `session_key`, Vision, Voice/PTT/KWS, and OneBot controls (still zero `node_modules`).

---

## 2. Whole-Project Comprehensive Audit Findings & Fixes

All 18 workspace crates/apps (Phase 1 + Phase 2) were audited across **headless isolation**, **security & privacy**, **concurrency & lifecycle**, **unsafe FFI/Win32 soundness**, and **UI hygiene**. Every real issue identified was fixed and covered by automated regression tests:

| # | Location | Severity | Finding | Fix & Verification |
| --- | --- | --- | --- | --- |
| 1 | `crates/meapet-config/src/lib.rs` | High | `ConfigV2::save` removed existing `config.json` before `fs::rename` on Windows, creating a crash data-loss window; Unix lacked explicit `0o600` mode | Replaced with PID-scoped temp file + Win32 `MoveFileExW(MOVEFILE_REPLACE_EXISTING \| MOVEFILE_WRITE_THROUGH)` on Windows and `0o600` + `sync_all` + atomic `fs::rename` on Unix |
| 2 | `crates/meapet-agent/src/openclaw.rs` + `crates/meapet-core/src/lib.rs` | High | Empty `identity_path` fell back to world-writable `/tmp/meapet_openclaw_device_identity.json` (`std::env::temp_dir()`) for an Ed25519 private key | `OpenClawConfig::load_identity()` now generates an ephemeral in-memory key when empty; `meapet-core` defaults persistent identities to a private sibling `openclaw_device_identity.json` next to `config.json` |
| 3 | `crates/meapet-core/src/lib.rs` | High | Local `submit_chat()` preempting an active OneBot turn cancelled the turn without releasing OneBot's `in_flight` slot, permanently wedging OneBot replies until restart | Threaded `onebot_turn_id: Option<String>` into `execute_turn` and released it via `release_onebot_turn_slot` on every terminal arm (`Complete`, `Cancelled`, `Error`); locked with E2E preemption regression test |
| 4 | `apps/meapet-desktop/src/lib.rs` | High | Broadcast consumer used `while let Ok(ev) = rx.recv().await`; a single `RecvError::Lagged` permanently killed speech bubble, Live2D expression/motion, and IPC panel event forwarding | Switched both headless and GUI bridges to `loop` handling `RecvError::Lagged(_) => continue` and `Closed => break`, plus poison-safe mutex locking |
| 5 | `crates/meapet-vision/src/capture.rs` | Medium | Empty/whitespace `CaptureScope::Application { application }` matched the first visible desktop window (`title.contains("") == true`), bypassing scope specificity | Rejects empty/whitespace `application` immediately with `CaptureError::Failed`; locked with unit test |
| 6 | `crates/meapet-direct/src/types.rs` + `crates/meapet-agent/src/{lib,hermes,openclaw}.rs` | Medium | `#[derive(Debug)]` on `DirectClientConfig`, `AgentLinkConfig`, `HermesConfig`, and `OpenClawConfig` exposed plaintext `api_key` / `auth_token` if formatted with `{:?}` | Implemented custom `fmt::Debug` masking non-empty credentials as `"***"` across all 4 structs; locked with unit test |
| 7 | `crates/meapet-direct/src/lib.rs` | Medium | `line_buf` in SSE streaming had no upper bound if upstream omitted newlines, risking unbounded RAM growth | Enforced `MAX_SSE_LINE_BYTES = 2 MiB` aborting cleanly with `ErrorCategory::Protocol` |
| 8 | `crates/meapet-onebot/src/validation.rs` + `crates/meapet-onebot/src/lib.rs` | Medium | `hub.push_urls` lacked `http(s)` URL validation and `push_event_http` read quick-operation JSON without a body size cap | Added strict `http(s)` + host validation in `validate_onebot_config` (unit tested) and bounded quick-op response reading to 256 KiB |
| 9 | `crates/meapet-core/src/lib.rs` + `crates/meapet-agent/src/hermes.rs` | Medium | `run_agent_turn` duplicated output on non-monotonic `replace: true` snapshots, dropped trailing `Final` text after partial deltas, and lacked `parser.overflowed()` abort; `HermesClient` dropped `message.complete` `content`/tail | Fixed `strip_prefix` deduplication, `Final` tail reconciliation (`content` + `text`), and `parser.overflowed()` abort; locked with `phase2_hermes_backend_and_companion_mcp_coexist_in_app_runtime` |
| 10 | `crates/meapet-mcp/src/lib.rs` | Low-Med | Axum buffered up to 2 MiB before Gate 1..6 checked `max_body_bytes` (64 KiB default) | Added `DefaultBodyLimit::max(max_body_bytes * 2)` layer on router while preserving structured JSON `413` responses |
| 11 | `apps/meapet-desktop/src/bubble.rs` | Low | `CreateDIBSection` returning non-null `hbm` with null `bits` skipped `DeleteObject(hbm)` | Added explicit `if !hbm.is_null() { DeleteObject(hbm); }` guard |
| 12 | `apps/meapet-desktop/src/lib.rs` | Low | `AlwaysDenyPrompter` import triggered `-D unused-imports` on Windows builds | Scoped imports cleanly by `#[cfg(target_os = "windows")]` / `#[cfg(not(target_os = "windows"))]` |

Verified clean during audit (zero defects found):
- **Headless Core Isolation**: `cargo tree -p <crate> --edges normal --locked` confirmed **0** UI/graphics/WebView/Live2D/Wayland dependencies across all **13** core crates (`meapet-protocol`, `meapet-audio`, `meapet-config`, `meapet-memory`, `meapet-conversation`, `meapet-direct`, `meapet-agent`, `meapet-mcp`, `meapet-tts`, `meapet-vision`, `meapet-voice`, `meapet-onebot`, `meapet-core`).
- **Panel XSS & Tauri Capabilities**: Zero `innerHTML`/`outerHTML`/`insertAdjacentHTML`/`eval`/`Function` sinks in `apps/meapet-panel/ui/`; `capabilities/default.json` remains minimal.
- **Vision Disk Safety**: Zero `fs::write` / `File::create` calls anywhere in `crates/meapet-vision`.
- **Legacy Reference Repo Integrity**: `git -C d:\githb\mea-pet-public status --short` returned empty (100% untouched).

---

## 3. Verified Windows x64 Measurements (2026-12-26)

### 3.1 Tests & Static Analysis

- `cargo test --workspace --locked`: **`127 passed, 0 failed, 0 ignored`** across all 18 crates/apps.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: **0 warnings**.
- `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`: **0 warnings**.
- Headless isolation audit: **13/13 core crates clean (0 violations)**.

### 3.2 Release Binary Sizes (Windows x64)

| Binary | Profile / Features | Size |
| --- | --- | --- |
| `meapet-desktop.exe` | Default (PNG/WebP + Phase 1 & 2 full core + tray + bubble + IPC) | **`21,163,008` B (`20.183 MiB`)** |
| `meapet-desktop.exe` | `--features live2d` (Cubism Core 5-r.5 statically linked) | **`21,598,208` B (`20.598 MiB`)** |
| `meapet-panel.exe` | Tauri v2 4-tab UI (zero `node_modules`) | **`9,240,064` B (`8.812 MiB`)** |
| `meapet-pet-window.exe` | Standalone transparent window | **`1,537,024` B (`1.466 MiB`)** |
| `gate4_tts_poc.exe` | TTS + Audio PoC / diagnostics | **`2,595,840` B (`2.476 MiB`)** |

### 3.3 Real Windows x64 Release E2E Verification

| Scenario | Verified Outcome | Status |
| --- | --- | --- |
| `--doctor --doctor-format json` (clean temp dir) | `overall_ready=false`, `memory.schema_version=6`, `backend=missing_api_key`, `vision=disabled`, `voice.input_devices=4` (real WASAPI mics probed), `onebot=disabled`, zero secrets | **PASS** |
| `--doctor --doctor-format json` (temp copy of legacy `config.example.json`) | Created `config.v1.bak.json`, preserved `$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN` unexpanded, migrated `mode=agent`, `vision`/`voice`/`onebot` present | **PASS** |
| Dual-process Headless IPC (`meapet-desktop.exe --headless` ↔ `meapet-panel.exe --smoke-test`, 25× Ping) | `ok=true`, `connect=0.064 ms`, **`p50=0.020 ms / p95=0.031 ms / max=0.180 ms`**, `chat_ack=turn_started:turn-1` (`0.129 ms`), `chinese_text_preserved=true`, exit `0`, `0` orphans | **PASS** |
| Live GUI Static Sprite (`meapet-desktop.exe --sprite ... --width 240`, tray + bubble + IPC) | **`WS=17.01 MiB`**, `Private=4.16 MiB`, `ok=true`, `chinese_text_preserved=true`, exit `0`, `0` orphans | **PASS** |

---

## 4. Honest Unverified Boundaries

1. **Linux / WSL2 Compilation & Runtime**: No persistent Linux `rustc`/`cargo` toolchain is available in WSL2 in this environment (`wsl -l -v` unavailable). Linux `#[cfg(target_os = "linux")]` code paths (`meapet-vision` Wayland `grim` pipe, `apps/meapet-desktop/src/bubble.rs` `meapet-layer-shell` overlay mounting, Unix `0o600` config/identity file creation) were audited by static inspection against exact crate signatures, not compiled/executed on a Linux host.
2. **External Live Services & Model Weights**: Hermes TUI Gateway, OpenClaw Gateway v4, OneBot v11 (reverse WS + Hub), Vision relay, and Direct LLM providers were verified end-to-end against local mock HTTP/WS servers in Rust tests rather than live external servers or paid cloud API keys. Live `sherpa-onnx` Silero VAD/KWS ONNX weights and physical-keyboard Chinese IME selection remain external runtime verification items.
