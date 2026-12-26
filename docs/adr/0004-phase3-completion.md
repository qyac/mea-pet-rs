# ADR 0004 — Phase 3 Full Completion (3A Pet Feel, 3B Voice/Attachments/Watcher, 3C Wizard/TTS/Updates)

- **Status**: Accepted / Verified on Windows x64 (2026-12-26)
- **Baseline**: Built on top of Phase 2 Ecosystem & Audit ([`0003-phase2-ecosystem-and-audit.md`](0003-phase2-ecosystem-and-audit.md))
- **Scope Decision**: Completed **Phase 3A**, **Phase 3B**, and **Phase 3C** deliverables per [`docs/phase3-roadmap.md`](../phase3-roadmap.md); **memory system intentionally preserved at Schema v6 compatible base** pending its standalone redesign.

---

## 1. Phase 3A — Pet Feel, Window State & Live2D Viewport Controls

- **Body-Zone Interaction Engine (`crates/meapet-core/src/interaction.rs`)**:
  - Maps opaque hit zones (`upper` / `lower_left` / `lower_right`) to pre-recorded `interaction_voices/{zone}/*.wav` clips (preferring writable `voice_cache_dir/{zone}` overrides), extracts bubble captions from filenames (`jp_别摸了.wav` → `"别摸了"`), enforces cooldown throttling (`cooldown_ms`), plays SFX via `AudioPlayer` (respecting `EchoGate` and `sfx_volume_percent`), computes `bubble_duration_ms(wav_dur, interaction_ms)`, triggers Live2D motions/expressions, awards 30-second-throttled affection, and falls back gracefully to built-in zone reactions when no external WAV assets are present.
- **Window State Persistence (`crates/meapet-config/src/phase3.rs`, `apps/meapet-desktop`, `apps/meapet-panel`)**:
  - Persists `pet_window_state.json` (screen coordinates, `size_factor`, `standby_click_through`) next to `config.json` (never mixed into `config.json`) on drag end, standby toggle, resize, and clean exit.
  - Multi-monitor work-area enumeration (`EnumDisplayMonitors` + `GetMonitorInfoW` in `meapet-pet-window`) and `clamp_position_to_work_areas()` keep mostly-visible windows untouched (`>= 50%` visible) while clamping offscreen coordinates cleanly into the nearest visible monitor work area.
  - Persists `wizard_window_state.json` in `meapet-panel` without allowing maximized bounds to overwrite normal `(x, y, width, height)`.
- **Pet Right-Click Context Menu, Tray Status & Live2D Viewport Tuner**:
  - Added non-blocking native Win32 pet right-click context menu ([`apps/meapet-desktop/src/context_menu.rs`](../../apps/meapet-desktop/src/context_menu.rs)) with panel summon, pat-head, voice toggle, screen watch, window size presets (`75%`/`100%`/`125%`/`150%`), standby toggle, update check, cancel, and quit.
  - Added live tray tooltip status updates (`思考回复中` / `正在收音` / `待机穿透中`) and Linux `StatusNotifierItem` / session DBus watcher bridge (`#[cfg(target_os = "linux")]`) in [`apps/meapet-desktop/src/tray.rs`](../../apps/meapet-desktop/src/tray.rs).
  - Added live runtime scaling (`size_factor` 30%–300% anchored at bottom-center for static PNG sprites) and OpenGL `glViewport` Live2D zoom/offset/FPS tuning in `meapet-pet-window` synced live from `meapet-panel` via `PanelCommand::UpdatePetDisplay`.

---

## 2. Phase 3B — Voice ASR Loop, Multimodal Attachments & Proactive Screen Watcher

- **ASR, Silero VAD, Global PTT & KWS Wake-Word Loop (`crates/meapet-voice/src/{asr,vad,kws,pipeline}.rs`, `crates/meapet-core/src/lib.rs`)**:
  - Added `AsrBackend` with dynamic `sherpa-onnx` v2.0.1 C-ABI inference (`SherpaOnnxAsrBackend`: offline SenseVoice with `use_itn=1`, offline Whisper with `task="transcribe"`, and streaming `OnlineRecognizer` / offline fallback Zipformer Transducer with variant-grouped discovery and no extra trailing silence padding), pure-Rust 16-bit PCM WAV encoder + linear 16 kHz resampler, and `OpenAiCompatibleAsrBackend` (multipart WAV POST to `/v1/audio/transcriptions`, redacted `Debug`).
  - Added `build_vad_backend()` preferring dynamic `SherpaSileroVadBackend` (with clean `EnergyVadBackend` fallback), `VoicePipelineProcessor` + `LiveVoiceSession::start_with_mode` (`cpal` → mono 16 kHz → `EchoGate` → Silero/Energy VAD or forced manual PTT → `AsrBackend` → `RuntimeEvent::VoiceStateChanged` + optional `auto_send`).
  - Added `SherpaKwsDetector` (v2.0.1 `SherpaOnnxKeywordSpotter` C ABI with immediate `ResetKeywordStream` on hit) + `LiveKwsListener` (`EchoGate`-coupled `cpal` loop).
  - Integrated `GlobalPushToTalk` (gated on `voice_input.enabled` + modifier safety check, hot-reloaded on config save, clean teardown on shutdown) and `LiveKwsListener` (strictly dual-gated on `voice_input.enabled && voice_input.wake_word.enabled`) into `AppRuntime`, forwarding `sherpa_library_path` consistently across ASR, VAD, and KWS.
  - Extended `VoiceDoctorReport` with honest `asr: AsrDoctorStatus`.
- **Multimodal Chat Attachments (`crates/meapet-protocol`, `crates/meapet-core`, `apps/meapet-panel`)**:
  - Raised bounded local NDJSON IPC cap (`MAX_IPC_FRAME_BYTES = 4 MiB`) and added `ChatAttachment` to `PanelCommand::SubmitChat`.
  - Enforced the privacy red line: `AppRuntime::submit_chat_with_attachments` hashes bytes in memory via SHA-256 and persists **only** `[{file_name, sha256}]` in `conversation_turns.file_attachments` (zero disk writes of file contents).
  - Delivers in-memory base64 images directly to all 4 Direct LLM protocols (`ContentPart::Image`), Hermes (`image.attach_bytes`), OpenClaw (`chat.send` `attachments`), and Agent Link v1 (`chat.submit` `attachments`).
  - Added attachment picker, clipboard image paste, and removable chips to `apps/meapet-panel/ui/`.
- **Proactive Screen Watcher & Region Drag Selection UI (`crates/meapet-vision/src/watcher.rs`, `apps/meapet-desktop/src/region_select.rs`)**:
  - Added `WatcherConfig` (strictly `enabled = false` by default), randomized interval scheduler (`compute_next_watch_delay_ms`), sensitive-screen redaction in `build_watch_prompt`, `enumerate_visible_windows()` for `CaptureScope::Application`, and `AppRuntime::trigger_watch_now` + background idle-only loop enforcing `resolve_vision_route`, `allow_cloud`, and per-shot `ConsentBroker` on every capture.
  - Added native Windows fullscreen semi-transparent drag-to-select overlay (`select_screen_region_interactive`) invoked when `CaptureScope::Region` is approved in `Win32ConsentPrompter` (`Esc` / right-click cancels cleanly).

---

## 3. Phase 3C — Complete Wizard, Advanced TTS & Safe Update Checker

- **Advanced TTS Pipeline (`crates/meapet-tts/src/{translation,gsv,voice_packs}.rs`)**:
  - **Cross-Language Non-LLM Translation (`translation.rs`)**: Script alignment check (`voice_text_language_relation` for `zh`/`ja`/`en`), independent `prefer_model_target_lang` & `translate_when_unsupported` switches in `TtsRouter`, provider rotation remembering last working provider, 15 s hard timeout, and hard cap of at most 3 attempts per segment (never used as LLM/TTS failure fallback).
  - **Dedicated GPT-SoVITS Subprocess Engine (`gsv.rs`)**: `TtsEngineKind::GptSovits` with mutex-serialized inference (zero concurrent GSV processes), fixed `GSV_INFER_SEED = 0`, per-language `reference_audios` + sidecar `.txt` fallback, and honest `GsvStatus` in `TtsDoctorReport`.
  - **Offline Voice Pack Discovery (`voice_packs.rs`)**: `scan_voice_packs()` inspecting local ONNX / VITS / GPT-SoVITS directories and reporting exact found/missing files.
- **Complete `meapet-panel` ConfigV2 Wizard & Connectivity Probes**:
  - 22 built-in Direct LLM provider presets (`builtin_provider_presets`), live connectivity & TTS audition probes (`TestConnectivity`), progressive-disclosure OneBot v11 transport panels (`forward_ws`, `reverse_ws`, `http_api`, `http_post`, `hub`) with checkboxes outside collapsible bodies and `reply_mode=hub` allowlist note, Vision/Watcher/ASR/TTS/Live2D viewport sections, and single-source-of-truth `PAID_CHANNEL_NOTICE` + `ACQUISITION_CHANNELS`.
- **Safe Metadata-Only Update Checker & Fail-Closed Protection Policy (`crates/meapet-core/src/updater.rs`, `crates/meapet-config/src/phase3.rs`)**:
  - `check_for_updates()` queries GitHub Release JSON & optional `SHA256SUMS.txt` (10 s timeout, skips drafts/prereleases unless enabled, **never downloads binaries or overwrites files**).
  - `assert_update_safe()` enforces fail-closed protection over `config.json`, `mea_memory.db*`, `logs/`, `voice_cache/`, `voice_asr/`, `addons/`, and `audio_cache/`.

---

## 4. Verified Windows x64 Measurements (2026-12-26)

### 4.1 Tests, Clippy & Security Audits

- `cargo test --workspace --locked`: **`153 passed, 0 failed, 0 ignored`** across all 18 workspace crates/apps.
- **Real `sherpa-onnx-c-api.dll` (v2.0.1) & ONNX Model Smoke Verification** (read-only against legacy external assets): `real_sherpa_silero_vad_smoke` (`silero_vad.onnx`), `real_sherpa_asr_smoke` (Zipformer `OnlineRecognizer`), and `real_sherpa_kws_smoke` (`KeywordSpotter`) — **`3/3 passed`** (`2.11s`).
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: **0 warnings**.
- `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`: **0 warnings**.
- **Headless Core Isolation (`cargo tree`)**: **13/13** core crates clean (**0** UI/graphics/WebView/Live2D/Wayland dependencies).
- **Panel XSS Audit**: **0** `innerHTML` / `outerHTML` / `insertAdjacentHTML` / `eval` / `Function` sinks in `apps/meapet-panel/ui/`.
- **Vision Zero-Disk Audit**: **0** `fs::write` / `File::create` / `OpenOptions` calls in `crates/meapet-vision/src/`.
- **Legacy Reference Repo**: `git -C d:\githb\mea-pet-public status --short` returned empty (100% untouched).

### 4.2 Windows x64 Release Binary Sizes

| Binary | Profile / Features | Size |
| --- | --- | --- |
| `meapet-desktop.exe` | Default (PNG/WebP + full Phase 1–3 core + tray + context menu + region selector + bubble + IPC) | **`23,300,608` B (`22.221 MiB`)** |
| `meapet-desktop.exe` | `--features live2d` (Cubism Core 5-r.5 statically linked) | **`23,742,464` B (`22.643 MiB`)** |
| `meapet-panel.exe` | Tauri v2 4-tab UI (complete Phase 3 wizard, zero `node_modules`) | **`9,402,880` B (`8.967 MiB`)** |
| `meapet-pet-window.exe` | Standalone native transparent pet window | **`1,617,920` B (`1.543 MiB`)** |
| `gate4_tts_poc.exe` | TTS + Audio PoC / diagnostics | **`2,599,424` B (`2.479 MiB`)** |

### 4.3 Live Windows x64 Release E2E Verification

| Scenario | Verified Outcome | Status |
| --- | --- | --- |
| `--doctor --doctor-format json` (clean temp dir) | `overall_ready=false`, `memory.schema_version=6`, `watcher.enabled=false`, `voice.asr.state=missing_model`, `tts.gpt_sovits.state=missing_python`, `voice.input_devices.count=4`, zero secrets | **PASS** |
| `--doctor --doctor-format json` (temp copy of legacy `config.example.json`) | Created `config.v1.bak.json`, preserved `$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN` verbatim without expansion | **PASS** |
| Dual-process Headless IPC (`meapet-desktop.exe --headless` ↔ `meapet-panel.exe --smoke-test`, 25× Ping) | `ok=true`, `connect=0.097 ms`, **`p50=0.022 ms / p95=0.039 ms / max=0.344 ms`**, `chinese_text_preserved=true`, `chat_ack=turn_started:turn-1`, exit `0`, `0` orphans | **PASS** |
| Live GUI Static Sprite (`meapet-desktop.exe` `--features live2d` binary, `--sprite ... --width 240`, tray + bubble + IPC) | **`WS=18.48 MiB`**, `p50=0.024 ms / p95=0.114 ms`, `ok=true`, `chinese_text_preserved=true`, **`pet_window_state.json` persisted on clean shutdown** (`x=1632, y=712, size_factor=1.0`), exit `0`, `0` orphans | **PASS** |

---

## 5. Honest Unverified Boundaries

1. **Linux / WSL2 Compilation & Runtime**: WSL2 in this environment still lacks a `rustc`/`cargo` toolchain (`command -v cargo rustc` exited `127`). Linux `#[cfg(target_os = "linux")]` paths (Wayland `meapet-layer-shell` overlay bubble, `grim` capture pipe, Linux `StatusNotifierItem` DBus probe, `scripts/wayland-smoke.sh`) were statically verified against crate APIs but not executed on a Linux host.
2. **External Live Services, Local Weights & Physical Peripherals**: OpenAI-compatible ASR, non-LLM TTS translation, GitHub Release update checks, Direct multimodal attachments, Hermes/OpenClaw/OneBot, and Vision relay were verified end-to-end against local mock HTTP/WS servers; `sherpa-onnx-c-api.dll` (v2.0.1) C-ABI loading and inference were verified against real `silero_vad.onnx` and Zipformer transducer ONNX weights. Live paid cloud APIs, SenseVoice/Whisper weights, live `gsv_infer.py` PyTorch weights, physical microphone voice pickup, and interactive drag-selection / Chinese IME desktop input remain external runtime verification items.
3. **Standalone Memory System Redesign**: Per [`docs/phase3-roadmap.md`](../phase3-roadmap.md) §1 & §5, legacy auto-summary pipelines were deliberately excluded; `crates/meapet-memory` remains at its Schema v6 compatible base awaiting the dedicated memory redesign project.
