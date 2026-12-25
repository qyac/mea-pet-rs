# ADR 0001: Phase 0 PoC Verification Results & Locked Architecture for Phase 1 MVP

- **Status**: Accepted / Frozen
- **Date**: 2026-12-26
- **Verified Baseline Commit**: `0686d6b` (`main`)
- **Supersedes**: Phase 0 open questions in [`docs/rewrite-plan.md`](../rewrite-plan.md) §2 & §6 (single-process vs. dual-process shell, Wayland chat-bubble strategy, Live2D optional feature boundary, and TTS subprocess/C-API viability)

---

## 1. Context & Phase 0 Goals

`mea-pet-rs` replaces the legacy Python/PyQt5 implementation (`d:\githb\mea-pet-public`, frozen at `5c5b76e`) to eliminate architectural debt (11 Mixins, 430+ `getattr`, 380+ broad `except Exception`, 312+ MiB PyInstaller bundle, Python 3.13/CRT/Qt5 crashes, PyQt5 GPLv3 licensing) while keeping the repository lightweight, pure MIT (with proprietary Live2D Core and heavy model assets strictly external), and committed to honest, machine-verifiable diagnostics (`--doctor --doctor-format json`, zero fake greens).

Before writing Phase 1 business logic (LLM clients, memory DB, conversation state machine), Phase 0 executed **Step 0 + 5 survival gates** to validate every high-risk platform boundary with real measurements:

| Stage | Scope | Representative Commits | Outcome |
|---|---|---|---|
| **Step 0** | Toolchain/SDK audit, strict `.gitignore`, reference docs copy, Cargo workspace & `meapet-layer-shell` migration | `ad19ec1` | **PASS** (Windows & WSL2 Linux) |
| **Gate 1** | Dual-platform native transparent window + per-pixel alpha click-through + drag + right-click | `ef11901`, `cd57c75`, `0686d6b` | **PASS** (Windows Release + WSL2 X11 & headless Sway 1.11) |
| **Gate 2** | Thin 15-function Live2D Cubism Native 5-r.5 C++ FFI (`meapet-live2d-sys`) + optional `feature = "live2d"` rendering with PNG/WebP fallback | `3fced9b`, `e30f250`, `0686d6b` | **PASS** (Windows Release + WSL2 build & software-EGL probe) |
| **Gate 3** | Headless local IPC (`meapet-protocol`) + dual-shell double-click summon + Tauri v2 interactive panel (`meapet-panel`) with Chinese IME guards | `260d0b5`, `4d6d491`, `eeafddc`, `0686d6b` | **PASS** (Windows Release + WSL2 Unix Socket IPC; physical IME typing caveat noted) |
| **Gate 4** | Headless `rodio` WASAPI playback + 0–100% live volume + echo-gating (`meapet-audio`), `sherpa-onnx` C API & persistent `vits_infer.py --serve` subprocess (`meapet-tts`) | `a1e6067`, `771e560`, `0686d6b` | **PASS** (Windows Release live WASAPI + both TTS engines verified) |
| **Gate 5** | Consolidate verified metrics, freeze architectural decisions, and document unverified boundaries | This ADR | **FROZEN** |

---

## 2. Verified Environment & Test Suite Hygiene (`0686d6b`)

### 2.1 Test & Toolchain Matrix
- **Windows x64** (`rustc` / `cargo` `1.97.1`, `rustup` `1.29.0`, MSVC `14.44.35207` / VS 2022 BuildTools, `cmake` `4.2.3`, `node` `v26.13.0`, `pnpm` `11.20.0`, `npm` `12.0.2`, `git` `2.54.0.windows.1`, Microsoft Edge WebView2 Runtime `159.0.4402.78`):
  - `cargo test --workspace --locked`: **60/60 passed** (`5` `meapet-audio`, `13` `meapet-layer-shell`, `2` `meapet-live2d-sys`, `4` `meapet-panel`, `20` `meapet-pet-window` unit + `2` `ipc_e2e`, `6` `meapet-protocol`, `4` `meapet-tts` unit + `4` `gate4`).
  - `cargo test -p meapet-live2d-sys --release --features cubism --locked`: **PASS** — real WGL `500×700` RGBA8 FBO on `mea.model3.json` (`canvas=5000×7000`, `opaque=48334`, `center_opaque=38037`, `pma_violations=0`, `frame_diff_pixels=46719`).
  - `cargo clippy --workspace --all-targets --locked -- -D warnings` (both default and `--all-features`): **0 warnings**.
- **WSL2 Ubuntu 26.04** (`Rust 1.97.1` in `$HOME/.cache/meapet-rs`, `Sway 1.11` headless, WSLg X11 + Mesa software EGL):
  - `cargo test --workspace --locked`: **103 passed, 0 failed, 1 ignored** (`pump::tests::live_init_configure_cleanup` manual L3 compositor test).
  - `cargo build --locked -p meapet-pet-window --features live2d`: **PASS** (upstream Cubism SDK C++ header warnings only).
- **Repository Hygiene (`0686d6b`)**:
  - Clean `main` tree; `apps/meapet-panel/src-tauri/gen/schemas/` gitignored and untracked; `scripts/wayland-smoke.sh` LF line endings; largest committed blob is `Cargo.lock` (`131 KB`).
  - **Zero** SDK files (`third_party/CubismSdkForNative/`), model weights (`.onnx`, `.pth`, `.ckpt`, `.moc3`), sprites (`.webp`/`.png`), SQLite databases, `config.json`, `node_modules/`, or `target/` artifacts committed.
  - **Headless boundary verified** via `cargo tree`: `meapet-protocol`, `meapet-audio`, and `meapet-tts` have **zero** `winit`, `tauri`, graphics, or WebView dependencies.

---

## 3. Verified Phase 0 Measurements (`0686d6b`)

### 3.1 Windows Release Binary Sizes

| Artifact | Configuration | Exact Size |
|---|---|---|
| `meapet-pet-window.exe` | Default (PNG/WebP + IPC, zero Cubism dep) | **`1,415,168` B (`1.350 MiB`)** |
| `meapet-pet-window.exe` | `--features live2d` (static `Live2DCubismCore_MD.lib`, zero DLL copy) | **`1,865,216` B (`1.779 MiB`)** |
| `meapet-panel.exe` | Tauri v2, static vanilla HTML/CSS/ESM UI (zero `node_modules`) | **`8,977,920` B (`8.562 MiB`)** |
| `gate4_tts_poc.exe` | `meapet-tts` + `meapet-audio` joint diagnostic/smoke binary | **`1,074,688` B (`1.025 MiB`)** |

*Context*: Combined default dual-shell binaries (`9.912 MiB`, or `10.341 MiB` with Live2D compiled in) represent a ~30× reduction relative to the legacy `312+ MiB` PyInstaller distribution.

### 3.2 Runtime Performance, Memory, Frame Rate & Latency

All Windows numbers below are **Release** builds measured on commit `0686d6b` (with live double-click summon & WebView2 GUI memory from Gate 3 verification `#34`). All WSL2 Linux numbers are **Debug** builds on `0686d6b` and are explicitly labeled as such.

| Gate / Scenario | Platform & Build | Target Budget | Measured Result | Status |
|---|---|---|---|---|
| **Gate 1 — Static Sprite** (`mea01A_001.webp`, `240×477`) | Windows Release | RSS `< 40 MiB`, Idle CPU `< 2%`, transparent pass-through, drag & right-click | `startup=86 ms`, **`WS=14.62 MiB`**, `Private=4.52 MiB`, **`idle_cpu=0.0%`**, `ex_style=0x00080198` (`WS_EX_LAYERED \| WS_EX_TOPMOST \| WS_EX_TOOLWINDOW`), `WM_NCHITTEST` `(0,0)=-1` / `(120,238)=1`, cross-process `WindowFromPoint` pass-through, zero-mousemove right-click, zero fringe | **PASS** |
| **Gate 1 — Wayland Layer Shell** (headless Sway 1.11, `scripts/wayland-smoke.sh`) | WSL2 Ubuntu Debug | Static alpha, transparent click, drag, opaque right-click | `PASS: static alpha, transparent click, drag and opaque right-click`, `backend=linux_wayland_layer_shell`, `startup=374 ms`, `drag_end origin=(180, 170)`, exit `0` | **PASS** (headless) |
| **Gate 1 — X11 Shape** (`mea01A_001.webp`, `240×477`, WSLg) | WSL2 Ubuntu Debug | X11 fallback when `zwlr_layer_shell_v1` absent | `backend=linux_x11_shape`, `startup=371 ms`, `WS=18.52 MiB`, `idle_cpu=0.4%`, exit `0` | **PASS** (debug) |
| **Gate 2 — Live2D 60 FPS** (`mea.model3.json`, `360×504`) | Windows Release | `5000×7000` canvas aspect, zero fringe, smooth animation | `canvas=5000×7000` (aspect `0.7143`), `startup=1407 ms`, `206` frames, **`avg_frame_ms=2.94 ms`**, **`measured_fps=57.75`**, `max_rgb_exceeding_alpha=0`, `animated_pixel_diff_count=22120`, `WS=349.93 MiB`, `Private=400.75 MiB`, `cpu=20.002%` (1 core), `WM_NCHITTEST -1/1` | **PASS** |
| **Gate 2 — Live2D 30 FPS** (`mea.model3.json`, `360×504`) | Windows Release | Smooth lower-CPU option, zero fringe | `startup=1350 ms`, `104` frames, **`avg_frame_ms=3.32 ms`**, **`measured_fps=29.02`**, `max_rgb_exceeding_alpha=0`, `animated_pixel_diff_count=22150`, `WS=339.83 MiB`, `Private=390.65 MiB`, `cpu=14.373%` (1 core), `WM_NCHITTEST -1/1` | **PASS** |
| **Gate 2 — Live2D Fallback** (invalid `--live2d` + `--sprite`) | Windows Release | Painless fallback, honest failure when no sprite | Fast-fails before WGL init → `WS=14.83 MiB`, `idle_cpu=0.0%`; broken `--live2d` without `--sprite` exits `1` | **PASS** |
| **Gate 2 — Live2D Linux EGL Probe** (`mea.model3.json`, `360×504`, 30 FPS) | WSL2 Ubuntu Debug (Mesa software EGL) | Linux compilation & EGL renderability | Rendered `106` frames (`28.05 FPS`, `avg_frame_ms=22.56 ms`, `pma_violations=0`, `WS=489.07 MiB`, `cpu=103.2%` due to Mesa software EGL + debug) | **MEASURED** (sw-EGL) |
| **Gate 3 — Named Pipe IPC** (`ipc_e2e`, 25× Ping, nearest-rank) | Windows Release | Latency `< 10 ms` | **`p50=0.021 ms`**, **`p95=0.029 ms`**, **`max=0.198 ms`** (~340× under 10 ms budget at p95) | **PASS** |
| **Gate 3 — Unix Socket IPC** (`meapet-protocol` 100× / `ipc_e2e` 25×) | WSL2 Ubuntu Debug | Latency `< 10 ms` | Loopback 100×: **`p50=0.092 ms` / `p95=0.165 ms` / `max=0.392 ms`**; `ipc_e2e` 25×: **`p50=0.116 ms` / `p95=0.191 ms` / `max=5.849 ms`** | **PASS** |
| **Gate 3 — Tauri v2 Panel Summon & Memory** (`WebView2 159.0.4402.78`) | Windows Release (`#34`) | Double-click summon, single-instance dedupe, UTF-8 Chinese | Visible in **`310 ms`**; 2nd double-click delivered `ShowPanel` with 1 panel process; `30.97 MiB` main WS + `104.66 MiB` WebView2 child WS (`~135.6 MiB` only while open, **`0 MiB` when closed**); Chinese UTF-8 `SubmitChat` `chinese_text_preserved=true` | **PASS** |
| **Gate 4 — `sherpa-onnx` v2.0.1 C API** (`model.onnx`, `8 kHz`, `174` spk) | Windows Release | Offline ONNX synthesis + WASAPI playback | `36921` samples (`4615 ms` audio, `bubble_duration_ms=5115`) in **`152 ms`** (**`RTF=0.033`**); WASAPI `rodio` volume sweep `0/25/60/100/10%` active, `150 ms` echo-gate hangover held & cleared (`true → false`), `stop()` latency **`0.024 ms`** | **PASS** |
| **Gate 4 — `vits_infer.py --serve`** (`vits_ft` Py 3.8.20 + `G_latest.pth`, `22050 Hz`) | Windows Release | Persistent warm subprocess + WAV playback, 0 orphans | Joint run: `startup=6564 ms`, Turn 1 `4365 ms` in **`1312 ms`** (`RTF=0.301`), Turn 2 warm same PID `4376 ms` in **`367 ms`** (`RTF=0.084`). VITS-only live playback run: `startup=6492 ms`, Turn 1 `4086 ms` in **`1360 ms`** (`RTF=0.333`), Turn 2 warm `4098 ms` in **`330 ms`** (`RTF=0.081`); WASAPI `rodio` played VITS WAV (`duration_ms=4086`, `bubble_duration_ms=4586`), `0/25/60/100/10%` volume & `150 ms` echo-gate verified, `stop()` latency **`0.024 ms`**, 0 orphan `python.exe` | **PASS** |

---

## 4. Locked Architectural Decisions for Phase 1 MVP

### Decision 1: Dual-Process Shell (`meapet-pet-window` + On-Demand Tauri v2 `meapet-panel`)
- **Decision**: Lock the **dual-process** architecture permanently. The pet process owns native rendering, transparency, hit-testing, gestures, and (in Phase 1) core runtime/IPC; `meapet-panel` (Tauri v2 with static vanilla HTML/CSS/ESM UI and zero `node_modules`) launches on demand and communicates over local Named Pipe (`\\.\pipe\meapet-ipc-<endpoint>`) on Windows and `0o600` Unix Domain Socket (`$XDG_RUNTIME_DIR/meapet-ipc-<endpoint>.sock`) on Linux using 64 KiB-bounded NDJSON (`meapet-protocol`).
- **Evidence**: Named Pipe IPC p95 is **`0.029 ms`** (`max 0.198 ms`) and Linux Unix Socket IPC p95 is **`0.165–0.191 ms`** — orders of magnitude below the `10 ms` budget. Closing the panel frees the entire **`~135.6 MiB`** WebView2/Tauri footprint back to the OS (`0 MiB` overhead while idle), and completely avoids `winit` vs. `WebKitGTK` main-thread event-loop conflicts on Linux Wayland.

### Decision 2: Static PNG/WebP Default Renderer + Optional `feature = "live2d"`
- **Decision**: Keep static PNG/WebP rendering as the **default, zero-SDK baseline** (`1.350 MiB` binary, `14.62 MiB` WS, `0.0%` idle CPU) and keep Live2D strictly behind `feature = "live2d"` (`meapet-live2d-sys` 15-function C ABI shim with compile-time embedded Cubism 5-r.5 Standard GLSL shaders and static `Live2DCubismCore` linkage).
- **Evidence**: Live2D active OpenGL rendering works cleanly with exact `5000×7000` canvas ratio and `max_rgb_exceeding_alpha=0` (zero fringe on `#FFFFFF` and `#000000`), but incurs `~340–350 MiB` Working Set and `14.4–20.0%` single-core CPU on Windows (`30–60 FPS`) due to GPU OpenGL driver state, `2×2048×2048` textures, and FBO readback. Keeping Live2D optional with automatic fast-fail fallback to static sprites guarantees low-end / headless / SDK-free environments always work cleanly.

### Decision 3: Platform-Adaptive Chat Bubble Strategy
- **Decision**:
  - **Windows & Linux X11**: Use native transparent floating bubble windows positioned relative to the pet window geometry.
  - **Linux Wayland**: Fall back to **`meapet-layer-shell` (`zwlr_layer_shell_v1`) offscreen-rasterized overlay** anchored via compositor margins, avoiding Wayland's restriction against client-side global popup positioning.
- **Evidence**: Gate 1 / Linux hardening proved `meapet-layer-shell` renders transparent alpha frames, dynamic per-rect `wl_region` input masks, and `wl_pointer` events cleanly under headless Sway 1.11, whereas WSLg lacked `zwlr_layer_shell_v1` (proving backend selection must probe `layer-shell` before `winit` window creation and fall back to X11 cleanly).

### Decision 4: Strictly Headless Core / Audio / TTS & Honest Diagnostics
- **Decision**:
  - Core crates (`meapet-protocol`, `meapet-audio`, `meapet-tts`, and upcoming `meapet-config`, `meapet-memory`, `meapet-conversation`, `meapet-direct`, `meapet-agent`, `meapet-mcp`, `meapet-core`) must **never** depend on `winit`, `tauri`, OpenGL, or WebView crates.
  - Keep **external persistent `vits_infer.py --serve`** (stdin/stdout JSON lines) for PyTorch/VITS and GPT-SoVITS — **never rewrite PyTorch or multilingual G2P in Rust**. Use dynamic loading of **`sherpa-onnx-c-api`** (`LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR` on Windows, `dlopen` on Linux) for lightweight offline ONNX TTS (`RTF=0.033`).
  - Preserve `meapet-audio`'s `rodio` + `EchoGate` (`150 ms` post-playback hangover, `0.024 ms` stop latency) and `bubble_duration_ms = max(min_bubble_ms, audio_duration_ms + 500)`.
  - Preserve honest `--doctor --doctor-format json` reporting distinguishing `ready`, `missing_library`, `load_failed`, `missing_model`, `missing_python`, and `missing_script`.

---

## 5. Explicitly Unverified Boundaries & Known Risks

The following areas were **not** verified on real hardware/sessions during Phase 0 and remain open risks to track in Phase 1/2:

1. **Bare-Metal Linux Desktop Environments & Linux Release Benchmarks**:
   - Linux verification ran under **WSL2 Ubuntu 26.04** (`Sway 1.11` headless + WSLg X11 + Mesa software EGL) using **debug** builds. Hardware-accelerated GPU Live2D on bare-metal GNOME, KDE Plasma, Sway, Hyprland, and Niri, as well as Linux release binary sizes/CPU/RSS and Linux `cargo clippy` (not installed in the WSL2 toolchain), have not yet been measured.
2. **Interactive Physical-Keyboard IME Typing**:
   - `apps/meapet-panel/ui/app.js` composition guards (`compositionstart`/`compositionupdate`/`compositionend`, `isComposing || keyCode === 229 || key === "Process"`, plus 40 ms post-`compositionend` debounce) and UTF-8 Chinese IPC round-trips were verified in code and automated IPC tests, but interactive physical-keyboard candidate selection on **Microsoft Pinyin**, Linux **`fcitx5`**, and **`ibus`** still requires manual desktop verification.
3. **Wayland Chat Bubble Implementation**:
   - The Wayland `meapet-layer-shell` bubble fallback strategy is locked here, but live bubble layout, text rasterization, and positioning against exclusive zones/panels are not yet implemented (scheduled for Phase 1).
4. **Multi-Seat, Multi-Monitor Mixed-DPI, Async Wayland Close, & OS Right-Click Menus**:
   - Headless Sway smoke tested a single seat at 1× scale; multi-seat input, mixed-DPI fractional scaling across monitors, asynchronous compositor `closed` races during frame upload, and native context-menu interception remain untested.
5. **Live2D Active Memory & CPU Overhead**:
   - Active Windows Live2D (`340–350 MiB` WS, `14.4–20.0%` single-core CPU at `30–60 FPS`) is significantly heavier than static sprites (`14.62 MiB` WS, `0.0%` idle CPU). Phase 1 should default Live2D to `30 FPS` (or configurable `30/60 FPS` + automatic idle throttle) and consider direct swapchain/DirectComposition optimization only if needed later.

---

## 6. Phase 1 MVP Kick-Off Roadmap

With Phase 0 frozen on `0686d6b`, Phase 1 proceeds strictly per [`docs/rewrite-plan.md`](../rewrite-plan.md) §2–§5:

1. **Foundation Crates (Headless, Unit-Tested)**:
   - Extend `meapet-protocol` with the 5-field `ReplySegment` (`display_text`, `voice_text`, `voice_language`, `mood`, `tts_style`) and BCP-47 language alias normalization.
   - Implement `meapet-config` (`ConfigV2`, `$ENV` / `${ENV}` placeholder preservation, lossless v1 → v2 migration with `config.v1.bak.json` backup).
   - Implement `meapet-memory` (direct SQLite Schema v6 compatibility, auto-backup before schema upgrade, 2048-dim sparse hash + `jieba-rs` retrieval, 7-tier affinity with daily cap 15, privacy-safe `file_attachments`, 30-day `summarized=1` retention cleanup).
   - Implement `meapet-conversation` (segmented reply parser, sentence slicer, single `CancellationToken` / `GenerationToken` presentation queue tying bubble duration and TTS playback with non-blocking text fallback).
2. **Backend & Control Crates (Headless)**:
   - `meapet-direct` (OpenAI Chat/Responses, Anthropic Messages, Ollama SSE streaming).
   - `meapet-agent` (Agent Link v1 WebSocket per [`docs/agent-link-v1.md`](../agent-link-v1.md)).
   - `meapet-mcp` (Companion MCP Streamable HTTP — 4 tools, `127.0.0.1` default, Bearer/mTLS per [`docs/backend-and-control.md`](../backend-and-control.md)).
   - Extend `meapet-tts` with MiMo cloud TTS alongside verified `sherpa-onnx` and `vits_infer.py --serve` backends.
3. **Runtime & Dual-Shell Product Assembly**:
   - `meapet-core` (`AppRuntime`, event bus, unified `--doctor --doctor-format json`).
   - `apps/meapet-desktop` (main binary integrating core runtime, tray, pet window, floating/Wayland bubble, and IPC) + wire `apps/meapet-panel` (setup wizard, real chat timeline, memory CRUD, diagnostics view).
