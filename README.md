# MeaPet PC (Rust Rewrite)

Lightweight, cross-platform (Windows & Linux X11/Wayland) desktop pet built in Rust with native transparent click-through rendering, optional Live2D Cubism Native integration, an on-demand Tauri v2 control panel, local offline/subprocess TTS, and low-latency WASAPI/ALSA audio playback.

- **Status**: **Phase 0 Complete (Gates 1–5 Frozen)** · **Phase 1 MVP Starting**
- **License**: Pure MIT for `mea-pet-rs` source code. Third-party optional **Live2D Cubism Core** (`third_party/CubismSdkForNative/`), character sprites, and voice models are **not** included in this repository and remain subject to their respective licenses.

---

## Workspace Layout

### Implemented in Phase 0 (`0686d6b` / `5f59a88`)

| Crate / App | Role | UI / Graphics Deps |
| --- | --- | --- |
| [`crates/meapet-protocol`](crates/meapet-protocol) | Headless NDJSON (64 KiB cap) IPC contract + Win32 Overlapped Named Pipe & Unix `0o600` Socket transport | **None (Headless)** |
| [`crates/meapet-audio`](crates/meapet-audio) | `rodio`/`cpal` WAV & PCM playback, real-time 0–100% volume control, 150 ms `EchoGate`, bubble duration helper | **None (Headless)** |
| [`crates/meapet-tts`](crates/meapet-tts) | Dynamic `sherpa-onnx` v2.0.1 C API loader + persistent `vits_infer.py --serve` subprocess + `gate4_tts_poc` `--doctor` | **None (Headless)** |
| [`crates/meapet-layer-shell`](crates/meapet-layer-shell) | Wayland `zwlr_layer_shell_v1` transparent overlay, multi-rect `wl_region` input mask, `wl_pointer` forwarding (safe non-Linux stubs) | Linux Wayland only |
| [`crates/meapet-live2d-sys`](crates/meapet-live2d-sys) | Optional (`feature = "cubism"`) 15-fn C ABI shim over Live2D Cubism Native 5-r.5 with compile-time embedded shaders | OpenGL (optional) |
| [`crates/meapet-pet-window`](crates/meapet-pet-window) | Native frameless transparent pet window (PNG/WebP default + optional `--features live2d`), alpha click-through, drag, right-click, IPC server | `winit` / Win32 / X11 / Wayland |
| [`apps/meapet-panel`](apps/meapet-panel) | On-demand Tauri v2 panel (vanilla HTML/CSS/ESM UI, zero `node_modules`), Ink-Sakura Night theme, Chinese IME guards | Tauri v2 / WebView |

### Planned Crates

- **Phase 1 (MVP)**: `meapet-config` (`ConfigV2` + v1→v2 migrator), `meapet-memory` (SQLite Schema v6 + `jieba-rs` sparse retrieval + affinity), `meapet-conversation` (`ReplySegment` + `CancellationToken` presentation queue), `meapet-direct` (OpenAI/Anthropic/Ollama SSE), `meapet-agent` (Agent Link v1 WS), `meapet-mcp` (Companion MCP Streamable HTTP), `meapet-core` (`AppRuntime` + unified `--doctor`), `apps/meapet-desktop`.
- **Phase 2**: `meapet-onebot`, `meapet-voice` (Silero VAD/KWS), `meapet-vision` (in-memory capture with per-shot privacy lock), Hermes/OpenClaw adapters.

---

## Verified Phase 0 Highlights (`0686d6b`)

Full verified benchmarks, methodology, and explicitly unverified boundaries are recorded in [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md):

- **Windows Release Binaries**: `meapet-pet-window.exe` **`1.350 MiB`** (default) / **`1.779 MiB`** (`--features live2d`), `meapet-panel.exe` **`8.562 MiB`**, `gate4_tts_poc.exe` **`1.025 MiB`**.
- **Gate 1 Transparent Sprite (Win Release, `240×477`)**: `14.62 MiB` Working Set, `0.0%` idle CPU, `WM_NCHITTEST` + `WindowFromPoint` pass-through, zero fringe; WSL2 headless Sway 1.11 Wayland smoke passes alpha/pass-through/drag/right-click.
- **Gate 2 Live2D (Win Release, `360×504`, `5000×7000` canvas)**: `57.75 FPS` (`2.94 ms/frame`) at 60 FPS target / `29.02 FPS` at 30 FPS target, `max_rgb_exceeding_alpha=0`, painless fallback to static sprite on error.
- **Gate 3 Dual-Process IPC**: Windows Named Pipe **`p50=0.021 ms / p95=0.029 ms / max=0.198 ms`**; WSL2 Unix Socket **`p50=0.092–0.116 ms / p95=0.165–0.191 ms`**; double-click panel summon `310 ms` (`0 MiB` WebView2 overhead when closed).
- **Gate 4 Audio + TTS**: `sherpa-onnx` v2.0.1 `RTF=0.033`; warm `vits_infer.py --serve` `RTF=0.081–0.084`; WASAPI `rodio` live 0–100% volume stepping, 150 ms echo-gate hangover, and `0.024 ms` `stop()` latency.

---

## Quickstart

### Prerequisites

- **Rust**: `1.85+` (verified on `1.97.1`)
- **Windows**: Visual Studio 2022 Build Tools (MSVC x64) + Microsoft Edge WebView2 Runtime (for `meapet-panel`)
- **Linux**: GCC/Clang, GTK3 / WebKitGTK dev headers (for `meapet-panel`), Wayland/X11 libs; `sway`, `grim`, `python3` for headless Wayland smoke
- **Optional Live2D (`--features live2d`)**: Extract Live2D Cubism SDK for Native 5 (`Core/`, `Framework/`, `Samples/`) into `third_party/CubismSdkForNative/` (gitignored) or point `MEAPET_CUBISM_SDK_DIR` to it

### Build & Test (Windows PowerShell / Linux Bash)

```bash
# Default workspace tests (zero Cubism SDK required)
cargo test --workspace --locked

# Strict Clippy (default & all-features when Cubism SDK is present)
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Build release binaries (default PNG/WebP + Tauri panel + TTS PoC)
cargo build --release --locked -p meapet-pet-window -p meapet-panel -p meapet-tts

# Optional: build pet window with Live2D Cubism Native statically linked
cargo build --release --locked -p meapet-pet-window --features live2d
```

### Run Local PoC Binaries

> Sprites, Live2D models, and TTS weights are kept external to this repository.

```powershell
# 1. Static PNG/WebP transparent pet window (double-click summons sibling meapet-panel)
./target/release/meapet-pet-window.exe --sprite "D:/path/to/sprite.webp" --width 240

# 2. Live2D transparent pet window (requires --features live2d build)
./target/release/meapet-pet-window.exe --live2d "D:/path/to/model.model3.json" --width 360 --fps 30

# 3. Standalone Tauri v2 panel attached to a running pet IPC endpoint
./target/release/meapet-panel.exe --ipc-endpoint "meapet-<pid>"

# 4. Honest TTS + Audio diagnostics JSON (distinguishes missing vs. load failure)
./target/release/gate4_tts_poc.exe --doctor --doctor-format json
```

### Linux Headless Wayland Smoke Test

```bash
cargo build --locked -p meapet-pet-window -p meapet-layer-shell --example headless_pointer
bash scripts/wayland-smoke.sh ./target/debug/meapet-pet-window ./target/debug/examples/headless_pointer
```

---

## Documentation

- [`HANDOFF.md`](HANDOFF.md) — Current project status, verified metrics summary, and Phase 1 MVP kick-off checklist
- [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md) — Frozen Phase 0 PoC benchmark report & architectural decisions ([ADR index](docs/adr/README.md))
- [`docs/rewrite-plan.md`](docs/rewrite-plan.md) — Original locked rewrite specification & data compatibility contracts (SQLite Schema v6, Config v1→v2, `ReplySegment`)
- [`docs/agent-link-v1.md`](docs/agent-link-v1.md) — Agent Link v1 WebSocket protocol specification
- [`docs/backend-and-control.md`](docs/backend-and-control.md) — Companion MCP & security boundary specification
- [`docs/design-system/MASTER.md`](docs/design-system/MASTER.md) — Ink-Sakura Night visual design system for `meapet-panel`
