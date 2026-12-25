# MeaPet PC Rust 重写项目交接文档（HANDOFF）

> **用途**：本文件用于将项目从旧仓库（PyQt5 版 `d:\githb\mea-pet-public`）完整交接给全新的 Rust 重写仓库会话。
> **阅读指令（给下一任 Agent）**：以下架构选型与边界均已和用户逐项确认完毕，**不要重新推翻或重复追问已拍板事项**；按第 5 节的起手清单核对本机环境后直接进入 Phase 0 搭建与 PoC 验证。

---

## 1. 背景与重写目标

- **产品定位**：MeaPet PC（Windows / Linux 桌面宠物，支持透明无边框渲染、点击穿透、直连 LLM / Agent 接入、分段回复气泡与语音同步、本地记忆与养成）。
- **重写动机**：旧 Python/PyQt5 仓库积累了大量历史架构债（主类 11 个 Mixin + 430+ 处 `getattr`、380+ 处宽泛 `except Exception`、PyInstaller 312+ MiB 体积、Python 3.13 / CRT / 系统 Qt5 混用崩溃、PyQt5 GPLv3 许可边界）。旧仓库已于 `2026-12-25`（提交 `5c5b76e`）在 README 挂出 Rust 重写预告并进入低频维护/功能冻结，新仓库从零保持极轻与纯 MIT（第三方可选 Live2D Core 与素材许可单独声明）。
- **开发纪律**：
  - 绝不把数百 MB 的模型权重、音频缓存或 Git LFS 大文件提交进新代码仓（重素材与模型走外部目录或 Release 扩展包）。
  - 延续旧仓的“实测诊断文化”：保留 `--doctor --doctor-format json`，把“缺依赖”与“加载失败”明确区分，绝不造假绿。

---

## 2. 已拍板的核心架构决策（锁定，勿重问）

1. **呈现层（双壳分离）**：
   - **原生桌宠窗（`meapet-pet-window`）**：`winit` + `glutin/glow`（或 `wgpu`）+ 原生透明点击穿透（Win32 `WS_EX_LAYERED` + 像素 alpha 命中；Linux X11 XShape；Linux Wayland 直接复用并收编旧仓已验证的 `layer_shell` Rust crate）。只负责渲染、拖拽、摸头/点击分区、视线鼠标跟随、右键菜单触发。
   - **交互面板（`meapet-panel`，Tauri v2 / WebView）**：负责配置向导、对话输入框、对话时间线、记忆 CRUD、开发者诊断面板与中文 IME（微软拼音 / Linux fcitx5 & ibus）；聊天气泡优先尝试透明浮窗，若 Wayland 定位受限则降级为 `layer-shell` 离屏光栅化叠加（由 Phase 0 Day 5 验证拍板）。
   - **单进程 vs 双进程**：若 Linux Wayland 下 `winit` 与 `WebKitGTK` 主线程事件循环冲突，直接采用**双进程模式**（主进程跑 Core + 原生桌宠窗，`meapet-panel` 按需唤起并通过本地 Named Pipe / Unix Socket IPC 通讯）。
2. **目标平台与 Live2D 推进策略**：
   - **Windows + Linux（X11 & Wayland）双平台起步**。
   - **先跑 1 周独立 Phase 0 PoC** 验通双平台透明穿透 + Live2D Cubism Native 极薄 C++ FFI；主线先以 PNG 渲染器跑通完整闭环，PoC 稳定后再以可选 feature（`feature = "live2d"`）合入主线，任何环境异常均可无痛回退 PNG。
   - **Live2D 封装边界**：在 `meapet-live2d-sys` 中仅通过 C ABI 封装 ~12–15 个必需函数（`init` / `dispose` / `gl_init` / `load` / `destroy` / `get_canvas_pixels` / `resize` / `update_and_draw` / `set_param` / `start_motion` / `set_expression` / `set_auto_blink` / `set_auto_breath`），不暴露复杂 C++ 对象。
3. **模块与功能分阶段边界（Cargo Workspace）**：
   - **Phase 1（MVP 核心闭环）**：
     - 直连 LLM（OpenAI Chat/Responses、Anthropic Messages、Ollama SSE）
     - Agent Link v1 WebSocket
     - Companion MCP Streamable HTTP（4 工具 + 默认回环 + Bearer/mTLS）
     - TTS：MiMo 云端 + `sherpa-onnx` 轻量离线 ONNX（Rust 调 C API）+ **外置常驻 VITS / GPT-SoVITS 子进程**（stdin/stdout JSON 行协议，**严禁重写 PyTorch / 多语言 G2P**）
     - 音频播放与音量控制：`rodio` / `cpal` + 回声门控
     - SQLite 记忆、好感度与时间线（含 CRUD 面板）
   - **Phase 2（按独立 crate 逐个补齐）**：
     - `meapet-agent` 补齐 Hermes TUI Gateway 与 OpenClaw Gateway v4
     - `meapet-onebot`（OneBot v11 正反 WS/HTTP + Hub，兼容 `dsh-onebot-relay`）
     - `meapet-voice`（`sherpa-onnx` Silero VAD / KWS / Push-to-Talk + 播音期门控）
     - `meapet-vision`（跨平台内存截屏 + 每次本地隐私确认锁 + `inherit`/`relay`）
4. **工程隔离与无 UI 依赖红线**：
   - 核心业务 crate（`meapet-core` 及所有协议/记忆/TTS crate）**禁止引入任何窗口/图形/WebView 依赖**，全部可无头 `cargo test`。
   - 用单一 `GenerationToken` / `CancellationToken`（`tokio_util`）贯穿对话、TTS 与气泡队列，根治切后端或打断时迟到结果串台。

---

## 3. 旧仓库高价值资产（本机绝对路径，按需引用/迁入）

旧仓库路径：`d:\githb\mea-pet-public`

| 旧仓路径 | 在新仓的用法 |
|---|---|
| `d:\githb\mea-pet-public\native\layer_shell` | **直接迁入**为 `crates/meapet-layer-shell`（3,916 行已实测通过的 Wayland `zwlr_layer_shell_v1` 穿透实现，可去掉 `cdylib`/`ctypes` 限制改暴露纯 Rust API + 可选 C API） |
| `d:\githb\mea-pet-public\docs\agent-link-v1.md` | **复制进新仓 `docs/`**，作为 Agent Link v1 协议单一真值源 |
| `d:\githb\mea-pet-public\docs\backend-and-control.md` | **复制进新仓 `docs/`**，Companion MCP 与安全边界规范 |
| `d:\githb\mea-pet-public\design-system\MASTER.md`（及 `pages/`） | **复制进新仓 `docs/design-system/`**，指导 Tauri 面板视觉风格 |
| `d:\githb\mea-pet-public\meapet\conversation\types.py` | 对照 `ReplySegment` 5 字段与 BCP-47 语言别名归一化表 |
| `d:\githb\mea-pet-public\meapet\memory\db.py` | 对照 `mea_memory.db` Schema v6 表结构与稀疏哈希算法 |
| `d:\githb\mea-pet-public\config.example.json` | 对照 v1 → v2 配置迁移字段映射 |
| `d:\githb\mea-pet-public\sprites\` & `live2d\model\mea_live2d\` | 仅在本机运行时作为外部测试素材引用，**不要提交大素材进新仓库** |

---

## 4. 必须遵守的旧数据兼容与核心契约

1. **`mea_memory.db`（Schema v6 平滑直读）**：
   - 必须能直接打开旧版 SQLite 数据库（当前 `SCHEMA_VERSION = 6`），做任何 schema 升级前自动备份 `mea_memory.db.bak.<timestamp>`。
   - 稀疏向量哈希算法与旧版一致：`VECTOR_DIM = 2048`，`h = (h * 31 + ch as u32) & 0xFFFF_FFFF; idx = h % 2048`，用 `jieba-rs` 分词（词权重 `1.0` + 单字权重 `0.5` + L2 归一化）。
   - 好感度 7 档：`0/10/30/50/70/85/95`，单日上限 `15`。
   - 隐私红线：`conversation_turns.file_attachments` 仅存 `[{file_name, sha256}]`，不落盘文件全文。
   - 顺手修复旧债：在维护任务中清理 `chat_history` 里 `summarized = 1` 且超保留期（默认 30 天）的历史行。
2. **`config.json`（v1 → v2 无损迁移）**：
   - Rust 内部只使用干净的 `ConfigV2`（带 `schema_version = 2`），告别旧版多字段冗余。
   - 迁移器读取旧 `config.json` 时，**保留 `$ENV_VAR` / `${ENV_VAR}` 占位符不将明文密钥回写磁盘**，并备份原文件为 `config.v1.bak.json`。
3. **统一分段协议（`ReplySegment`）**：
   - 必填 5 字段：`display_text`、`voice_text`、`voice_language`、`mood`、`tts_style`（显式空 `tts_style` 合法）。
   - 气泡时长规则：`max(min_bubble_ms, audio_duration_ms + 500ms)`；TTS 失败立即回退纯文本气泡，绝不阻塞。
4. **安全与隐私底线**：
   - 普通日志绝不写入 API Key、认证头、推理内容、内部工具参数/结果、截图内容。
   - Companion MCP 默认仅监听 `127.0.0.1`、单 IP 白名单、Bearer Token 鉴权、LAN 默认要求 HTTPS/mTLS。
   - 屏幕截图默认关闭、每次本地确认、仅内存传递不落盘。

---

## 5. 目标 Cargo Workspace 结构

```text
<new-repo>/
├── Cargo.toml
├── HANDOFF.md
├── docs/                              # 协议规范、ADR 与设计系统
├── crates/
│   ├── meapet-protocol/               # 纯数据结构：ReplySegment、事件信封、错误码
│   ├── meapet-config/                 # ConfigV2、$ENV 解析、v1 迁移器
│   ├── meapet-memory/                 # SQLite (Schema v6 兼容)、jieba-rs 检索、好感度
│   ├── meapet-conversation/           # 分段协议解析、句级切片、Presentation 状态机
│   ├── meapet-direct/                 # OpenAI / Anthropic / Ollama 流式客户端
│   ├── meapet-agent/                  # MVP: Agent Link v1；Phase 2: Hermes / OpenClaw
│   ├── meapet-mcp/                    # Companion MCP HTTP + Bearer/mTLS
│   ├── meapet-tts/                    # MiMo / sherpa-onnx / 外置 VITS&GSV 子进程
│   ├── meapet-audio/                  # rodio 播放、音量、回声门控
│   ├── meapet-core/                   # AppRuntime、事件总线、--doctor JSON
│   ├── meapet-layer-shell/            # 迁自旧仓 native/layer_shell
│   ├── meapet-live2d-sys/             # 可选 feature="live2d"，Cubism Native 薄 C++ FFI
│   ├── meapet-pet-window/             # 原生透明窗 + PNG/Live2D 渲染 + 穿透 + 手势
│   ├── meapet-onebot/                 # [Phase 2]
│   ├── meapet-voice/                  # [Phase 2]
│   └── meapet-vision/                 # [Phase 2]
└── apps/
    ├── meapet-desktop/                # 主程序入口 + 托盘 + IPC
    └── meapet-panel/                  # Tauri v2 面板（向导 / 输入框 / 时间线 / 记忆 CRUD）
```

---

## 6. 下一会话起手清单（Phase 0 · 7 天 PoC）

**原则**：在写业务代码前，先用 1 周依次跑通 4 个底层生死门，每关留存实测数据；任何一关受阻立即在 PoC 内调整架构。

1. **Step 0 — 环境体检与骨架初始化**：
   - 检查本机 `rustc` / `cargo` / MSVC Build Tools / `cmake` / `node` / `pnpm`（或 `npm`）及 Live2D Cubism Native SDK 本地存放路径。
   - 初始化 Git 仓库、严格 `.gitignore`（排除 `target/`、模型权重、`.db`、`config.json`、`audio_cache/`、`third_party/CubismSdkForNative/`）。
   - 创建根 `Cargo.toml`（Workspace）并迁入 `meapet-layer-shell` 验证 `cargo check` 通过。
2. **门禁 1（Day 1–2）— 双平台原生透明窗 + 点击穿透**：
   - 用 `meapet-pet-window` 最小 Demo 加载旧仓一张带 alpha 的 PNG 立绘；
   - **验收**：Windows 与 Linux 真机透明无黑边；透明区点击穿透、不透明区可拖拽；右键不丢失；空闲 CPU < 2%、常驻内存 < 40 MB。
3. **门禁 2（Day 3–4）— Live2D Cubism Native C++ FFI**：
   - 实现 `meapet-live2d-sys` 约 12 个 C ABI 函数，在门禁 1 窗口加载旧仓 `mea.model3.json`；
   - **验收**：透明背景无白边/预乘 alpha 正确；眨眼/呼吸/鼠标跟随/动作播放流畅；正确读出 `5000x7000` 像素画布比例；Windows + Linux 均可编译。
4. **门禁 3（Day 5）— 双壳协同与中文 IME**：
   - 跑通原生桌宠窗双击唤起 Tauri v2 面板、中文输入法打字提交、IPC 回传控制桌宠动作；
   - **验收**：IPC 延迟 < 10 ms；Windows（微软拼音）与 Linux（fcitx5/ibus）中文 IME 正常；拍板单进程 vs 双进程以及 Wayland 下气泡呈现方案。
5. **门禁 4（Day 6）— `sherpa-onnx` + `rodio` 音频联调**：
   - Rust 调 `sherpa-onnx` C API 跑通离线 ONNX TTS，用 `rodio` 播放并验证 0–100% 音量实时调节，同时验证调用外部 `vits_infer.py --serve` 子进程。
6. **门禁 5（Day 7）— 复盘与 ADR 冻结**：
   - 记录 4 项实测数据（体积、内存、帧率、延迟），写入 `docs/adr/0001-phase0-poc.md`，正式开启 Phase 1 MVP 开发。
