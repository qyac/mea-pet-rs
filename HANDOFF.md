# MeaPet Rust 交接 · 2026-12-26（Phase 3A/3B/3C + Memory v2 全量完成与实测验收）

## 1. 当前状态与总目标

**Phase 0（Gates 1–5）、Phase 1 MVP、Phase 2 生态与全仓审计、Phase 3（3A 桌宠交互/窗口持久化/Live2D 视口微调、3B 语音 ASR 闭环/多模态附件/主动看屏 Watcher 与框选截图 UI、3C 完整 22 厂商向导/GPT-SoVITS/非 LLM 跨语种配音翻译/离线语音包/安全更新检查与白名单策略），以及 Memory v2 记忆系统重构（SQLite Schema v7、FTS5+向量 RRF、睡眠期整理与分域隐私隔离）均已完成并在 Windows x64 实测通过。**

- **Phase 0 基线**：[`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md)
- **Phase 1 MVP 记录**：[`docs/adr/0002-phase1-mvp.md`](docs/adr/0002-phase1-mvp.md)
- **Phase 2 交付与全仓审计报告**：[`docs/adr/0003-phase2-ecosystem-and-audit.md`](docs/adr/0003-phase2-ecosystem-and-audit.md)
- **Phase 3 完整交付与实测记录**：[`docs/adr/0004-phase3-completion.md`](docs/adr/0004-phase3-completion.md)
- **Memory v2 记忆系统重构记录**：[`docs/adr/0005-memory-v2.md`](docs/adr/0005-memory-v2.md)（已完成落地与全仓 `157/157` 实测验证）

---

## 2. Workspace 架构总览（18 个 Crate / App）

### 严格无头核心层（13 个 Crate，已通过 `cargo tree` 验证 0 UI/图形/WebView 依赖）

| Crate | 核心能力 |
| --- | --- |
| `crates/meapet-protocol` | 本地 NDJSON IPC（4 MiB 上限支持内存图片附件，Win32 Named Pipe / Unix `0o600` Socket）、`ChatAttachment`、5 字段 `ReplySegment`、统一 4 工具 `CapabilityRegistry`、全量 Phase 3 `PanelCommand` 与 `RuntimeEvent` 推送 |
| `crates/meapet-config` | `ConfigV2`（含 Phase 2/3 `vision`/`watcher`/`voice_input.asr`/`onebot`/`click_feedback`/`tts.translation`/GSV/`update`）、`$ENV_VAR` 原子保存不展开、v1→v2 无损迁移、独立 `pet_window_state.json`/`wizard_window_state.json` + 多屏安全区夹紧、22 厂商预设、付费渠道免责常量与 `assert_update_safe` 覆盖保护白名单 |
| `crates/meapet-memory` | SQLite Schema v7（v6 自动备份无损升级）、`jieba-rs` FTS5 + 可选稠密向量 RRF 混合检索、Prompt Cache 友好上下文拼装、双时间线软失效、核心档案槽位 / 角色每日日记 / 关键词世界书 / 时效惦记事项、睡眠期纯整理引擎、Markdown 导出、7 档好感度与元数据级 `file_attachments`（严格 0 UI / 0 HTTP 依赖） |
| `crates/meapet-conversation` | 分段流式解析、句级切片、单一 `CancellationToken`/`GenerationGuard`、`TurnPresentation` 音画同步与 TTS 失败即时回退 |
| `crates/meapet-direct` | OpenAI Chat/Responses SSE、Anthropic Messages SSE、Ollama NDJSON（全部 4 协议原生支持 `ContentPart::Image` 多模态直传、首事件前重试、2 MiB 单行上限、reasoning 抑制、Debug 密钥脱敏） |
| `crates/meapet-agent` | 统一 `AgentBackend`：**Agent Link v1** + **Hermes TUI Gateway**（含 `image.attach_bytes`）+ **OpenClaw Gateway v4**（Ed25519 身份 + `chat.send` `attachments`） |
| `crates/meapet-mcp` | Companion MCP Streamable HTTP（6 道安全门禁、具体 IP 字面量、常量时间 Bearer `>= 32` 字符、TLS/mTLS、`DefaultBodyLimit`） |
| `crates/meapet-audio` | `rodio`/`cpal` 播放、实时 0–100% 音量、150 ms `EchoGate`、气泡时长公式 `max(min, audio + 500ms)` |
| `crates/meapet-tts` | 动态 `sherpa-onnx` C API、常驻 `vits_infer.py --serve`、串行固定种子 `GptSovitsBackend`（`seed=0` + 按语种参考音频）、MiMo 云端 TTS、非 LLM 跨语种机器翻译（单段上限 3 次、语种脚本校验）、离线 ONNX/VITS/GSV 语音包扫描与统一 `TtsRouter` |
| `crates/meapet-vision` | 隐私优先纯内存截屏（Win32 GDI / Linux Wayland `grim` 管道、零落盘、单次授权锁、`allow_cloud` 门禁）、`enumerate_visible_windows` 应用列表、Ollama/MiMo 视觉中转与默认关闭的 `Watcher` 调度/敏感画面脱敏提示 |
| `crates/meapet-voice` | `EchoGate` 联动 `VadSegmenter`（优先 `SherpaSileroVadBackend`，缺失回退能量 VAD）、`SherpaKwsDetector` + `LiveKwsListener` 唤醒词流式推理、Win32 `RegisterHotKey` PTT、**本地 `SherpaOnnxAsrBackend`（SenseVoice / Whisper 离线 + Zipformer 流式/离线双模，`sherpa-onnx` v2.0.1 C API）与 OpenAI 兼容 HTTP `/audio/transcriptions`**，以及 `cpal` 实时麦克风采集闭环 |
| `crates/meapet-onebot` | 纯 CQ 编解码、全 4 传输（`forward_ws`/`reverse_ws`/`http_api`/`http_post`）+ 双向 Hub（17 动作白名单、8 MiB 上限、串行 `PendingTurn` 队列） |
| `crates/meapet-core` | `AppRuntime` 总编排、身体分区互动引擎（`interaction_voices/` 预录语音 + 冷却 + 好感）、多模态附件 SHA-256 隐私入库、实时语音输入闭环（含全局热键 PTT 与双重隐私门控 KWS 常驻唤醒）、Watcher 调度、连通性/TTS 试听探针、只读 GitHub Release 更新检查与聚合 `--doctor --doctor-format json` |

### 平台与桌面壳层（5 个 Crate / App）

- `crates/meapet-layer-shell` · `crates/meapet-live2d-sys` · `crates/meapet-pet-window`（支持多屏工作区枚举、静态立绘底中锚点热缩放、`glViewport` Live2D 实时缩放/偏移/帧率微调与语义事件钩子）
- `apps/meapet-desktop`（主宿主：`--doctor` / `--headless` / GUI + Win32 托盘实时状态提示 & Linux `StatusNotifierItem` DBus 桥接 + 桌宠本体右键菜单 + `pet_window_state.json` 持久化 + 全屏半透明鼠标拖选区域截图 UI + 透明气泡）
- `apps/meapet-panel`（4 标签页 Tauri v2 静态前端，零 `node_modules`、零 XSS 注入点：聊天附件 chips & 剪贴板贴图、语音收音开关、完整 22 厂商预设 ConfigV2 向导、OneBot 渐进展开面板、Live2D 视口实时滑块、连通性/试听/语音包/更新检查、付费免责声明与 `wizard_window_state.json` 持久化）

---

## 3. 全仓测试、审计与 Windows x64 实测结果（2026-12-26）

- **全仓单测与集成测试**（`cargo test --workspace --locked`）：**`157 passed, 0 failed, 0 ignored`**（含 Memory v2 Schema v6→v7 迁移、FTS5+向量 RRF、分域隐私隔离与睡眠期整理 Mock HTTP E2E）
- **本机真实 `sherpa-onnx-c-api.dll`（v2.0.1）三引擎实测**（只读引用旧仓外置资产）：`real_sherpa_silero_vad_smoke`（真 `silero_vad.onnx` + `EchoGate` 门控）、`real_sherpa_asr_smoke`（真 Zipformer 流式 `OnlineRecognizer`）、`real_sherpa_kws_smoke`（真 `KeywordSpotter` 流式解码）**`3/3 passed`**
- **严格 Clippy**：默认与 `--all-features` 下均 **0 警告**（`-D warnings`）
- **无头核心隔离审计**：全部 **13/13** 核心 crate **0 项** UI/图形/WebView 依赖
- **安全与隐私静态审计**：`apps/meapet-panel/ui/` **0** 处 XSS 危险汇；`crates/meapet-vision/src/` **0** 处写盘调用；旧版 Python 仓库 **0** 改动
- **Windows Release 制品体积**（Phase 3 Release E2E 实测）：
  - `meapet-desktop.exe`：**`23,300,608` B（`22.221 MiB`）**（默认）/ **`23,742,464` B（`22.643 MiB`）**（`--features live2d`）
  - `meapet-panel.exe`：**`9,402,880` B（`8.967 MiB`）**
  - `meapet-pet-window.exe`：**`1,617,920` B（`1.543 MiB`）**
- **Release 真机 E2E 实测**：
  - `--doctor --doctor-format json`（洁净目录）：`overall_ready=false`，`watcher.enabled=false`，`voice.asr.state=missing_model`，`tts.gpt_sovits.state=missing_python`，`mics=4`，零密钥泄露（Memory v2 落地后 `schema_version=7`）。
  - `--doctor`（旧仓 `config.example.json` 副本）：生成 `config.v1.bak.json`，`$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN` 原样保留未展开。
  - Headless 双进程 IPC（25× Ping）：`ok=true`，`connect=0.097 ms`，**`p50=0.022 ms / p95=0.039 ms / max=0.344 ms`**，`chinese_text_preserved=true`，退出码 `0`，零孤儿进程。
  - Live GUI 静态立绘（`--features live2d` 二进制）：**`WS=18.48 MiB`**，`p50=0.024 ms / p95=0.114 ms`，`ok=true`，`chinese_text_preserved=true`，退出时自动写出 `pet_window_state.json`，退出码 `0`，零孤儿进程。

---

## 4. 明确未验证边界（如实披露）

1. **Linux / WSL2 编译与实机运行**：当前 WSL2 仍无 `rustc`/`cargo` 工具链（`command -v cargo rustc` 返回 127），Linux `#[cfg(target_os = "linux")]` 路径（Wayland `meapet-layer-shell` 气泡、`grim` 管道、Linux `StatusNotifierItem` DBus 探测、`scripts/wayland-smoke.sh`）仅完成静态签名与代码核查，尚未在 Linux 实机重跑。
2. **外部真实服务、模型权重与物理桌面交互**：ASR HTTP、非 LLM 翻译、GitHub Release 更新检查、多模态直连/Agent、OneBot、Vision 中转均已通过本地真实 HTTP/WS 服务器端到端验证；`sherpa-onnx-c-api.dll`（v2.0.1）动态加载与 Silero VAD / Zipformer ASR / KWS 推理已通过真实 DLL + 真实 ONNX 权重实测。真实收费云端 API、SenseVoice/Whisper 模型权重、外部 `gsv_infer.py` PyTorch 权重、真实物理麦克风人声拾音与桌面中文 IME 物理选词仍需人工真机点验。
3. **其余未迁移项**：
   - **外围下载器与打包**：离线语音包下载/校验/安装器（`onnx_voice_pack.py`/`vits_pack.py`）、互动语音批量预缓存工具、自动更新下载器、Wayland Fidus 贴片定位（`fidus_position.py`）与 `.github/workflows` 发布流水线尚未迁移。
   - **Linux 桌面壳补齐**：Linux `StatusNotifierItem` 托盘目前仅为 DBus 探针、框选截图与右键菜单在非 Windows 端为降级路径。

---

## 5. 快速回归命令

```powershell
# 全仓测试与严格 Clippy
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# 构建 Release 双壳制品
cargo build --release --locked -p meapet-desktop -p meapet-panel -p meapet-pet-window
cargo build --release --locked -p meapet-desktop --features live2d

# 统一诊断 JSON
./target/release/meapet-desktop.exe --doctor --doctor-format json
```
