# MeaPet Rust 交接 · 2026-12-26（Phase 1 MVP 完成）

## 1. 当前状态与总目标

**Phase 0（Step 0 + Gates 1–5）与 Phase 1 MVP（阶段 1A/1B/1C + 双壳集成）均已完成并在 Windows x64 实测通过。**

- **Phase 0 基线**冻结于 [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md)（`0686d6b` / `5f59a88`）。
- **Phase 1 MVP 里程碑记录**归档于 [`docs/adr/0002-phase1-mvp.md`](docs/adr/0002-phase1-mvp.md)（基线 `8127c52`）。
- **Phase 1 MVP**实现了完整业务闭环：“`meapet-panel` 面板输入 / 配置 / 记忆管理 → `meapet-protocol` 本地 IPC → `meapet-core::AppRuntime` → 直连 LLM（OpenAI Chat/Responses、Anthropic Messages、Ollama）/ Agent Link v1 WebSocket / Companion MCP Streamable HTTP → `meapet-conversation` 分段流式解析与单一 `CancellationToken` 呈现状态机 → `meapet-tts`（`sherpa-onnx` / `vits_infer.py --serve` / MiMo）+ `meapet-audio` → `meapet-desktop` 原生透明桌宠、Win32 托盘与 Ink-Sakura Night 透明气泡 + `meapet-memory` Schema v6 记忆与好感度”。

---

## 2. Phase 1 MVP 交付清单（15 个 Workspace Crate / App）

### 阶段 1A — 严格无头协议、配置、记忆与对话基座

| 路径 | 核心交付 | UI 依赖 |
| --- | --- | --- |
| `crates/meapet-protocol` | 新增 `ReplySegment`（必填 5 字段：`display_text`、`voice_text`、`voice_language`、`mood`、`tts_style`，显式空 `tts_style` 合法）、BCP-47 语言别名归一化、统一 4 工具 `CapabilityRegistry`（`meapet_say`/`meapet_express`/`meapet_get_state`/`meapet_capture_screen`）、Phase 1 IPC 命令与 `RuntimeEvent` 异步推送 | **无（Headless）** |
| `crates/meapet-config` | `ConfigV2`（`schema_version = 2`）、`$ENV_VAR` / `${ENV_VAR}` 占位符解析（回写磁盘严禁展开明文密钥）、旧版 `config.json` v1 → v2 无损迁移器（自动生成 `config.v1.bak.json`，已对旧仓 `config.example.json` 副本实测验证） | **无（Headless）** |
| `crates/meapet-memory` | 直读兼容旧版 `mea_memory.db` Schema v6（升级前自动备份 `mea_memory.db.bak.<timestamp>`）、精确 2048 维滚动哈希（`h = (h * 31 + ch) & 0xFFFF_FFFF; idx = h % 2048`）+ `jieba-rs`（词 `1.0` + 单字 `0.5` + L2 归一化）、7 档好感度（`0/10/30/50/70/85/95`，日上限 `15`）、`file_attachments` 仅存 `[{file_name, sha256}]`、定期清理 30 天以上 `summarized = 1` 历史行 | **无（Headless）** |
| `crates/meapet-conversation` | 分段流式/全量解析器（同时兼容 `<MEAPET_SEGMENT>`/`<MEAPET_DONE />` 与旧版 `<MEA_PET_SEGMENT>`/`<MEA_PET_DONE />`）、`SentenceBuffer` 句级切片、单一 `GenerationGuard`/`TurnToken`（`CancellationToken`）、`TurnPresentation` 状态机（TTS 关闭流式直出、TTS 开启按 `max(min_bubble_ms, audio_duration_ms + 500)` 同步、TTS 失败即时回退纯文本气泡） | **无（Headless）** |

### 阶段 1B — 严格无头后端、控制通道与统一 TTS 路由

| 路径 | 核心交付 | UI 依赖 |
| --- | --- | --- |
| `crates/meapet-direct` | OpenAI Chat Completions SSE、OpenAI Responses SSE、Anthropic Messages SSE、Ollama NDJSON 流式客户端，支持首事件前指数退避重试、安全错误映射（不泄密钥/原始响应）、reasoning 抑制 | **无（Headless）** |
| `crates/meapet-agent` | Agent Link v1 双向 WebSocket 客户端（严格对照 [`docs/agent-link-v1.md`](docs/agent-link-v1.md)）：信封校验、`control.hello`/`control.ready`、`tools.snapshot`、幂等 `tool.call` 缓存、`chat.*`、`control.ping`/`pong`、断线重连与回合重放 | **无（Headless）** |
| `crates/meapet-mcp` | Companion MCP Streamable HTTP 服务端（严格对照 [`docs/backend-and-control.md`](docs/backend-and-control.md) §8）：统一 4 工具、仅接受具体 IP 字面量、默认 `127.0.0.1`、单 IP 白名单、`Host`/`Origin` 校验、常量时间 Bearer（`>= 32` 字符）、限流与请求体上限、TLS 与真实 `WebPkiClientVerifier` 双向 mTLS | **无（Headless）** |
| `crates/meapet-tts` | 新增 MiMo 云端 TTS 客户端与统一 `TtsRouter`（整合 `sherpa-onnx`、`vits_infer.py --serve`、`mimo`）及诚实诊断 | **无（Headless）** |

### 阶段 1C — 运行时组装与双壳桌面产品

| 路径 | 核心交付 | UI 依赖 |
| --- | --- | --- |
| `crates/meapet-core` | `AppRuntime`、`RuntimeEvent` 广播总线、4 项统一能力执行器、IPC 分发器、聚合 `--doctor --doctor-format json` | **无（Headless）** |
| `crates/meapet-pet-window` | 新增 `PetControlHandle`、`PetWindowHooks` 与 `run_pet_window_with_hooks`（原 `run_pet_window` 零破坏） | `winit` / Win32 / X11 / Wayland |
| `apps/meapet-desktop` | 主桌面宿主进程：支持 `--doctor --doctor-format json`、`--headless`（完整 `AppRuntime` + IPC）、GUI 模式（静态立绘 / 可选 `--features live2d` + 原生 Win32 托盘 `Shell_NotifyIconW` + Ink-Sakura Night 预乘透明气泡 `WS_EX_LAYERED` + `--exit-after-ms` 干净退出） | `meapet-pet-window` / Win32 |
| `apps/meapet-panel` | 升级为 4 标签页 Tauri v2 面板（仍零 `node_modules`，纯静态 HTML/CSS/ESM + Ink-Sakura Night 主题 + 中文 IME 组合态保护）：对话时间线、记忆 CRUD、ConfigV2 向导、诊断与控制（`meapet://runtime-event` 实时桥接） | Tauri v2 / WebView |

---

## 3. Phase 1 实测结果（Windows x64，2026-12-26）

### 3.1 编译、测试、Clippy 与无头隔离审计

- **全仓单测与集成测试**（`cargo test --workspace --locked`）：**`107 passed, 0 failed, 0 ignored`**
  - `meapet-agent` 3 · `meapet-audio` 5 · `meapet-config` 5（含旧仓 `config.example.json` 副本实测） · `meapet-conversation` 7 · `meapet-core` 4（Direct/TTS 回退/Agent Link v1/Companion MCP 全链路） · `meapet-desktop` 4（headless IPC 对话/记忆 CRUD/配置/doctor + 气泡预乘 Alpha） · `meapet-direct` 3（4 协议 + 重试） · `meapet-layer-shell` 13 · `meapet-live2d-sys` 2 · `meapet-mcp` 4（6 道安全门禁 + 真实 CA 签发 mTLS） · `meapet-memory` 9（v4→v6 备份 + 旧仓 `mea_memory.db` 副本实测 + 30 天已摘要历史清理） · `meapet-panel` 4 · `meapet-pet-window` 20 + 2 (`ipc_e2e`) · `meapet-protocol` 11 · `meapet-tts` 7 + 4 (`gate4`)。
- **严格静态检查**：
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`：**0 警告**
  - `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`：**0 警告**
- **无头核心隔离审计**（`cargo tree -p <crate> --edges normal`）：全部 10 个核心 crate（`meapet-protocol`、`meapet-audio`、`meapet-config`、`meapet-memory`、`meapet-conversation`、`meapet-direct`、`meapet-agent`、`meapet-mcp`、`meapet-tts`、`meapet-core`）均 **0 项** `winit`/`tauri`/`wry`/`tao`/`webview2`/`meapet-live2d-sys`/`meapet-layer-shell`/`gtk`/`webkit2gtk` 依赖。

### 3.2 Windows Release 制品体积

| 制品 | 构建配置 | 精确字节 / 体积 |
| --- | --- | --- |
| `meapet-desktop.exe` | 默认（PNG/WebP + 全套 Phase 1 核心、托盘、气泡、IPC） | **`18,485,760` B（`17.629 MiB`）** |
| `meapet-desktop.exe` | `--features live2d`（静态链接 Cubism Core 5-r.5） | **`18,920,448` B（`18.044 MiB`）** |
| `meapet-panel.exe` | Tauri v2 四标签页静态前端（零 `node_modules`） | **`9,239,040` B（`8.811 MiB`）** |
| `meapet-pet-window.exe` | 默认（PNG/WebP + IPC，Phase 0 兼容独立窗） | **`1,537,024` B（`1.466 MiB`）** |
| `gate4_tts_poc.exe` | `meapet-tts` + `meapet-audio` 诊断与烟测工具 | **`2,595,840` B（`2.476 MiB`）** |

### 3.3 Release 真机端到端实测数据

| 实测场景 | 实测指标与输出 | 结论 |
| --- | --- | --- |
| **`--doctor --doctor-format json`（洁净临时目录）** | `doctor_schema_version=1`，`overall_ready=false`，`backend.state="missing_api_key"`，`memory.schema_version=6`，`audio.backend="wasapi"` / `state="ready"`（`扬声器 (Realtek(R) Audio)`），TTS 诚实区分 `missing_library` / `missing_python` / `missing_api_key`，零密钥泄露 | **PASS** |
| **`--doctor`（旧仓 `config.example.json` + `mea_memory.db` 临时副本）** | 自动创建 `config.v1.bak.json`，迁移后 `config.json` 保持 `$MEA_PET_HERMES_DASHBOARD_SESSION_TOKEN` 未展开（`env_placeholder_preserved=True`），`mode=agent`，`memory.schema_version=6`，`overall_ready=false` | **PASS** |
| **双进程 Headless IPC**（`meapet-desktop.exe --headless` ↔ `meapet-panel.exe --smoke-test`，25× Ping） | `ok=true`，Named Pipe **`p50=0.020 ms / p95=0.036 ms / max=0.240 ms`**（<< 10 ms），`chat_ack="turn_started:turn-1"`，`chinese_text_preserved=true`，自动退出码 `0`，零孤儿进程 | **PASS** |
| **Live GUI 静态立绘**（`meapet-desktop.exe --sprite mea01A_001.webp --width 240`，含托盘+透明气泡+全套运行时） | **`WS=18.20 MiB`**（< 40 MiB），`Private=5.32 MiB`，**空闲单核 CPU `0.0%`**（< 2%），`window_size=[240, 477]`，Named Pipe 25× **`p50=0.018 ms / p95=0.029 ms / max=0.408 ms`**，`chinese_text_preserved=true`，自动退出码 `0`，零孤儿进程 | **PASS** |
| **Live GUI Live2D**（`meapet-desktop.exe --features live2d --live2d mea.model3.json --width 360 --fps 30`） | `canvas=5000×7000`，`size=360×504`，`startup=2500 ms`，`WS=374.11 MiB`，Named Pipe 10× **`p50=0.018 ms / p95=0.266 ms`**，`live2d motion started: Idle:0`，`chinese_text_preserved=true`，零孤儿进程 | **PASS** |

---

## 4. 明确未验证边界（如实披露）

1. **Linux / WSL2 下 Phase 1 新增 crate 的编译与运行实测**：本次运行环境 WSL2 Ubuntu 未检测到可用的系统级 `rustc`/`cargo`（Phase 0 缓存目录无常驻工具链），因此 Phase 1 新增的 7 个无头 crate 与 `apps/meapet-desktop` 尚未在 Linux/WSL2 下重跑 `cargo test`；`apps/meapet-desktop/src/bubble.rs` 中 Wayland `meapet-layer-shell` 气泡离屏表面挂载与 Linux 系统托盘仍留待 Linux 实机/WSL2 工具链补验。
2. **外部真实云端 API Key 联调**：`meapet-direct`（4 协议）、`meapet-agent`（Agent Link v1）、`meapet-mcp`（含 mTLS）、`meapet-tts`（MiMo）均已通过本地真实 HTTP/HTTPS/WS/mTLS 服务器端到端自动化测试，但未使用真实收费云端 API Key 发起外网请求。
3. **物理键盘中文 IME 选词交互**：`meapet-panel` 的 IME 组合态防误触逻辑与 UTF-8 中文 IPC 往返已测通，物理键盘实打（微软拼音 / `fcitx5` / `ibus`）仍需人工桌面点验。
4. **屏幕截图工具 `meapet_capture_screen`**：Phase 1 已按架构注册到统一 `CapabilityRegistry` 并受隐私策略保护（默认返回受控提示，不写磁盘/不进日志），真实内存态截屏管线（`meapet-vision`）按计划在 Phase 2 实现。

---

## 5. 下一步：Phase 2 路线图

- **Linux 实测补齐**：在 Linux / WSL2 安装常驻 Rust 工具链后执行 `cargo test --workspace --locked`、`cargo clippy`、Wayland 气泡 `meapet-layer-shell` 实机挂载与 `scripts/wayland-smoke.sh` 回归。
- **`crates/meapet-vision`**：隐私优先的纯内存屏幕/窗口捕获（单次授权锁、零落盘、零日志图像内容），接入 `meapet_capture_screen`。
- **`crates/meapet-voice`**：本地 Silero VAD / 唤醒词（与 `meapet-audio::EchoGate` 联动防自触发）。
- **`crates/meapet-onebot` & 外部生态适配**：OneBot v11 通道与 Hermes / OpenClaw 桥接适配器。

---

## 6. 关键开发纪律与快速回归命令

- **绝不修改旧仓库** `d:\githb\mea-pet-public`；**严禁提交**重资产、`.db*`、`config.json`、`third_party/CubismSdkForNative/`、`node_modules/` 或 `apps/meapet-panel/src-tauri/gen/schemas/`。
- **日志与隐私红线**：严禁打印 API Key、认证头、推理内容、聊天原文、工具参数/结果或截图内容；`config.json` 保存时永不展开 `$ENV_VAR`。
- **本地提交纪律**：无远端仓库，除非用户明确要求，切勿 `git push`。

```powershell
# 全仓测试与严格 Clippy
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# 构建 Release 双壳制品
cargo build --release --locked -p meapet-desktop -p meapet-panel -p meapet-pet-window -p meapet-tts
cargo build --release --locked -p meapet-desktop --features live2d

# 统一诊断 JSON
./target/release/meapet-desktop.exe --doctor --doctor-format json
```
