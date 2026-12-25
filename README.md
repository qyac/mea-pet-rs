# MeaPet PC (Rust Rewrite)

Lightweight, cross-platform (Windows & Linux X11/Wayland) desktop pet built in Rust with native transparent click-through rendering, optional Live2D Cubism Native integration, an on-demand Tauri v2 control panel, local SQLite memory & affection, multi-backend streaming chat (Direct LLM / Agent Link v1 / Companion MCP), and low-latency TTS + WASAPI/ALSA audio playback.

- **Status**: **Phase 0 Frozen** · **Phase 1 MVP Complete (Verified on Windows x64)**
- **License**: Pure MIT for `mea-pet-rs` source code. Third-party optional **Live2D Cubism Core** (`third_party/CubismSdkForNative/`), character sprites, and voice models are **not** included in this repository and remain subject to their respective licenses.

---

## Workspace Layout (15 Crates & Apps)

### Headless Core Crates (Verified 0 UI / Graphics / WebView Dependencies)

| Crate | Role |
| --- | --- |
| [`crates/meapet-protocol`](crates/meapet-protocol) | NDJSON (64 KiB cap) local IPC (Win32 Named Pipe / Unix `0o600` Socket), 5-field `ReplySegment`, BCP-47 alias normalization, unified 4-tool `CapabilityRegistry`, `RuntimeEvent` push notifications |
| [`crates/meapet-config`](crates/meapet-config) | `ConfigV2` (`schema_version = 2`), `$ENV_VAR`/`${ENV_VAR}` placeholder resolver (never expands secrets on disk save), lossless v1 → v2 migrator (`config.v1.bak.json`) |
| [`crates/meapet-memory`](crates/meapet-memory) | SQLite Schema v6 compatibility (auto-backup `mea_memory.db.bak.<ts>`), 2048-dim rolling hash + `jieba-rs` sparse retrieval, 7-tier affection (`0/10/30/50/70/85/95`, daily cap `15`), metadata-only `file_attachments`, 30-day summarized history cleanup |
| [`crates/meapet-conversation`](crates/meapet-conversation) | Segmented reply streaming parser (`<MEAPET_SEGMENT>` & legacy `<MEA_PET_SEGMENT>`), `SentenceBuffer`, single `CancellationToken`/`GenerationGuard`, `TurnPresentation` queue with immediate text-only fallback on TTS failure |
| [`crates/meapet-direct`](crates/meapet-direct) | Streaming Direct LLM clients: OpenAI Chat Completions SSE, OpenAI Responses SSE, Anthropic Messages SSE, Ollama NDJSON (retry-before-first-event, safe errors, reasoning suppression) |
| [`crates/meapet-agent`](crates/meapet-agent) | Agent Link v1 bidirectional WebSocket client ([`docs/agent-link-v1.md`](docs/agent-link-v1.md)): envelope validation, `control.hello`/`ready`, `tools.snapshot`, idempotent `tool.call`, `chat.*`, reconnect + turn replay |
| [`crates/meapet-mcp`](crates/meapet-mcp) | Companion MCP Streamable HTTP server ([`docs/backend-and-control.md`](docs/backend-and-control.md) §8): unified 4 tools, concrete IP literals (`127.0.0.1` default), single-IP allowlist, `Host`/`Origin` checks, constant-time Bearer (`>= 32` chars), rate limit, body cap, TLS + `WebPkiClientVerifier` mTLS |
| [`crates/meapet-audio`](crates/meapet-audio) | `rodio`/`cpal` WAV & PCM playback, real-time 0–100% volume control, 150 ms `EchoGate`, bubble duration helper `max(min_bubble_ms, audio_duration_ms + 500)` |
| [`crates/meapet-tts`](crates/meapet-tts) | Dynamic `sherpa-onnx` v2.0.1 C API loader, persistent `vits_infer.py --serve` subprocess, MiMo cloud TTS client, unified `TtsRouter`, honest `--doctor` |
| [`crates/meapet-core`](crates/meapet-core) | `AppRuntime` orchestrator, `RuntimeEvent` broadcast bus, capability handlers, IPC dispatcher, unified `--doctor --doctor-format json` |

### Platform & Desktop Shell Crates / Apps

| Crate / App | Role |
| --- | --- |
| [`crates/meapet-layer-shell`](crates/meapet-layer-shell) | Wayland `zwlr_layer_shell_v1` transparent overlay, multi-rect `wl_region` input mask, `wl_pointer` forwarding (safe non-Linux stubs) |
| [`crates/meapet-live2d-sys`](crates/meapet-live2d-sys) | Optional (`feature = "cubism"`) 15-fn C ABI shim over Live2D Cubism Native 5-r.5 with compile-time embedded shaders |
| [`crates/meapet-pet-window`](crates/meapet-pet-window) | Native frameless transparent pet window (PNG/WebP default + optional `--features live2d`), alpha click-through, drag, right-click, `PetWindowHooks` host integration |
| [`apps/meapet-desktop`](apps/meapet-desktop) | Phase 1 MVP desktop host: `--doctor`, `--headless`, and GUI mode (pet window + native Win32 tray + Ink-Sakura Night transparent speech bubble + local IPC) |
| [`apps/meapet-panel`](apps/meapet-panel) | On-demand 4-tab Tauri v2 panel (vanilla HTML/CSS/ESM, zero `node_modules`), Ink-Sakura Night theme, Chinese IME guards: Chat Timeline, Memory CRUD, ConfigV2 Wizard, Diagnostics & Controls |

### Planned for Phase 2

- `meapet-vision` (in-memory screen capture with per-shot privacy lock), `meapet-voice` (Silero VAD/KWS), `meapet-onebot`, Hermes/OpenClaw adapters, and Linux release + Wayland live bubble mounting.

---

## Verified Phase 1 MVP Highlights (Windows x64)

- **Workspace Tests**: `cargo test --workspace --locked` — **107/107 passed** (0 failed, 0 ignored).
- **Strict Clippy**: `cargo clippy --workspace --all-targets --locked -- -D warnings` (default & `--all-features`) — **0 warnings**.
- **Headless Isolation**: `cargo tree` audit across all 10 core crates — **0 UI/graphics/WebView dependencies**.
- **Windows Release Binary Sizes**:
  - `meapet-desktop.exe`: **`17.629 MiB`** (default) / **`18.044 MiB`** (`--features live2d`)
  - `meapet-panel.exe`: **`8.811 MiB`** (4-tab Tauri v2 static UI, zero `node_modules`)
  - `meapet-pet-window.exe`: **`1.466 MiB`** (default standalone window)
  - `gate4_tts_poc.exe`: **`2.476 MiB`**
- **Live Release E2E Measurements**:
  - **Live GUI Static Sprite (`meapet-desktop.exe`, `240×477` + tray + bubble + full `AppRuntime`)**: **`18.20 MiB`** Working Set (`5.32 MiB` Private), **`0.0%`** idle CPU, Named Pipe IPC **`p50=0.018 ms / p95=0.029 ms / max=0.408 ms`**, `chinese_text_preserved=true`, exit `0`, `0` orphan processes.
  - **Live GUI Live2D (`meapet-desktop.exe --features live2d`, `360×504`, `5000×7000` canvas, 30 FPS)**: `374.11 MiB` WS, Named Pipe IPC **`p50=0.018 ms / p95=0.266 ms`**, `live2d motion started: Idle:0`, `0` orphan processes.
  - **Headless Dual-Process IPC (`meapet-desktop.exe --headless` ↔ `meapet-panel.exe --smoke-test`)**: **`p50=0.020 ms / p95=0.036 ms / max=0.240 ms`**, `chinese_text_preserved=true`.
  - **Honest Diagnostics & Legacy Migration (`--doctor --doctor-format json`)**: verified on both clean dirs (`overall_ready=false`, `missing_api_key`, WASAPI `ready`, Schema v6) and temp copies of legacy `config.example.json` + `mea_memory.db` (`config.v1.bak.json` created, `$ENV_VAR` placeholders preserved unexpanded).

> **Unverified boundaries**: Phase 1 crates have not yet been re-tested under Linux/WSL2 (no persistent `rustc` toolchain in WSL2 during this run), external paid cloud API keys were tested via local mock servers rather than live internet billing endpoints, and physical-keyboard IME candidate selection requires manual desktop testing. Phase 0 PoC baselines (including WSL2 Sway 1.11 Wayland smoke) remain archived in [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md).

---

## Quickstart

### Prerequisites

- **Rust**: `1.85+` (verified on `1.97.1`)
- **Windows**: Visual Studio 2022 Build Tools (MSVC x64) + Microsoft Edge WebView2 Runtime (for `meapet-panel`)
- **Linux**: GCC/Clang, GTK3 / WebKitGTK dev headers (for `meapet-panel`), Wayland/X11 libs; `sway`, `grim`, `python3` for headless Wayland smoke
- **Optional Live2D (`--features live2d`)**: Extract Live2D Cubism SDK for Native 5 (`Core/`, `Framework/`, `Samples/`) into `third_party/CubismSdkForNative/` (gitignored) or point `MEAPET_CUBISM_SDK_DIR` to it

### Build & Test

```bash
# Full workspace unit & integration tests (zero Cubism SDK required)
cargo test --workspace --locked

# Strict Clippy (default & all-features when Cubism SDK is present)
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Build Phase 1 release binaries (default PNG/WebP + 4-tab Tauri panel + TTS PoC)
cargo build --release --locked -p meapet-desktop -p meapet-panel -p meapet-pet-window -p meapet-tts

# Optional: build desktop host with Live2D Cubism Native statically linked
cargo build --release --locked -p meapet-desktop --features live2d
```

### Run Phase 1 Desktop Host & Panel

> Sprites, Live2D models, and TTS weights are kept external to this repository.

```powershell
# 1. Honest unified diagnostics JSON (auto-migrates legacy v1 config with config.v1.bak.json)
./target/release/meapet-desktop.exe --doctor --doctor-format json

# 2. Desktop host with static PNG/WebP sprite, native tray, transparent bubble, and IPC
./target/release/meapet-desktop.exe --sprite "D:/path/to/sprite.webp" --width 240

# 3. Desktop host with Live2D model (requires --features live2d build)
./target/release/meapet-desktop.exe --live2d "D:/path/to/model.model3.json" --sprite "D:/path/to/fallback.webp" --width 360 --fps 30

# 4. Headless runtime + IPC server (for automation / server testing)
./target/release/meapet-desktop.exe --headless --ipc-endpoint "meapet-dev"

# 5. On-demand 4-tab Tauri v2 panel attached to a running desktop IPC endpoint
./target/release/meapet-panel.exe --ipc-endpoint "meapet-dev"
```

---

## Documentation

- [`HANDOFF.md`](HANDOFF.md) — Current Phase 1 MVP completion handoff, verified metrics, unverified boundaries, and Phase 2 roadmap
- [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md) — Frozen Phase 0 PoC benchmark report & architectural decisions ([ADR index](docs/adr/README.md))
- [`docs/rewrite-plan.md`](docs/rewrite-plan.md) — Original locked rewrite specification & data compatibility contracts (SQLite Schema v6, Config v1→v2, `ReplySegment`)
- [`docs/agent-link-v1.md`](docs/agent-link-v1.md) — Agent Link v1 WebSocket protocol specification
- [`docs/backend-and-control.md`](docs/backend-and-control.md) — Companion MCP & security boundary specification
- [`docs/design-system/MASTER.md`](docs/design-system/MASTER.md) — Ink-Sakura Night visual design system for `meapet-panel`
