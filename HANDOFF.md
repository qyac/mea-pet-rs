# MeaPet Rust 交接 · 2026-12-26 00:18（UTC+8）

## 1. 当前总目标与验收标准

接续 Windows / Linux 桌宠 Rust 重写：**Phase 0（Step 0 + Gates 1–5）已全部收口并提交至 `main`**，冻结于 [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md)（基线代码 `0686d6b` + ADR `5f59a88`）。下一步正式进入 **Phase 1 MVP**，实现“面板输入 → 后端流式回复（直连 LLM / Agent Link v1 / Companion MCP）→ 分段气泡与语音同步 → 本地记忆与好感度”完整业务闭环。

已锁定的核心红线（原始完整架构方案原样归档于 [`docs/rewrite-plan.md`](docs/rewrite-plan.md)，勿重新推翻）：
- 透明像素点击穿透、实体可拖拽、右键与双击可用；静态空闲单核 CPU < 2%、RSS < 40 MiB；双进程本地 IPC p95 < 10 ms。
- 严格无 UI 依赖隔离：所有协议、配置、记忆、对话、直连/Agent/MCP、音频与 TTS crate 禁止引入窗口/图形/WebView 依赖，全部可无头 `cargo test`。
- 实测诊断文化：保留 `--doctor --doctor-format json`，严格区分“缺依赖”与“加载失败”，绝不造假绿。

---

## 2. Phase 0 已交付清单（均已提交至 `main`）

| 路径 | 提交 | 关键交付 |
| --- | --- | --- |
| `.gitignore`, `Cargo.toml`, `docs/` | `ad19ec1`, `0686d6b` | 严格排除 `target/`、模型权重、`.db*`、`config.json`、`audio_cache/`、`third_party/CubismSdkForNative/`、`node_modules/`、`apps/meapet-panel/src-tauri/gen/schemas/`；迁入 `agent-link-v1.md`、`backend-and-control.md`、`design-system/`。 |
| `crates/meapet-layer-shell` | `ad19ec1`, `0686d6b` | 迁自旧仓 `native/layer_shell` 的 Wayland `zwlr_layer_shell_v1` 桥接：跨平台安全 Rust API（非 Linux 返回 `UnsupportedPlatform`）、可选 Linux `c-abi`、多矩形 `InputRect` 轮廓区域、`wl_seat`/`wl_pointer` 指针事件转发与 `headless_pointer` 示例。 |
| `crates/meapet-live2d-sys` | `3fced9b` | 15 函数薄 C ABI 封装 Live2D Cubism Native 5-r.5（`feature = "cubism"` 可选；编译期嵌入 Standard GLSL 着色器；Windows/Linux 静态链接 `Live2DCubismCore`；无外部 GLEW 依赖；含真实 WGL `500×700` 离屏 FBO 测试）。 |
| `crates/meapet-pet-window` | `ef11901`, `cd57c75`, `e30f250`, `4d6d491`, `0686d6b` | 双平台原生透明桌宠窗：默认零 SDK 的 PNG/WebP 预乘渲染 + 可选 `--features live2d`（精确 `5000×7000` 比例与无痛回退）；Win32 `WS_EX_LAYERED` + `WM_NCHITTEST` + 零 `WM_MOUSEMOVE` 右键/双击；Linux Wayland（`meapet-layer-shell`）与 X11（`XShape` + 缓冲复用）；内置 IPC Server 与双击单实例唤起面板。 |
| `crates/meapet-protocol` | `260d0b5` | 严格无头 NDJSON（64 KiB 上限）双壳 IPC 协议与零 async 阻塞传输：Windows 全双工 Overlapped Named Pipe + Unix `0o600` Domain Socket，支持请求 ID 关联、`ShowPanel` 异步推送与断线重连。 |
| `apps/meapet-panel` | `eeafddc`, `0686d6b` | Tauri v2 按需交互面板（纯静态 HTML/CSS/ESM，零 `node_modules`），落盘 Ink-Sakura Night 设计系统、中文 IME 组合态防误触（`compositionstart/end` + `isComposing`/`keyCode===229`/`Process` + 40 ms 保护）、nearest-rank 延迟统计与 `--smoke-test`。 |
| `crates/meapet-audio` | `a1e6067`, `0686d6b` | 严格无头 `rodio`（WASAPI / ALSA）播放引擎：PCM/浮点 WAV 严谨解析、实时 0–100% 音量调节、`EchoGate`（150 ms 尾延时防回声自触发）、`stop()` 即时打断与 `bubble_duration_ms = max(min_bubble_ms, audio_duration_ms + 500)`。 |
| `crates/meapet-tts` | `771e560`, `0686d6b` | 严格无头双引擎 TTS：`sherpa-onnx` v2.0.1 C API 动态加载 + 常驻 `vits_infer.py --serve` JSON 行子进程（复用热 PID、超时恢复、退出零孤儿进程）+ `gate4_tts_poc` 联合诊断与 `--doctor --doctor-format json`。 |
| `scripts/wayland-smoke.sh` | `0686d6b` | 隔离无头 Sway 1.11 Wayland 验收脚本（LF 行尾），覆盖透明渲染、穿透点击、虚拟指针拖拽与不透明右键退出。 |
| `docs/adr/0001-phase0-poc.md` | `5f59a88` | Phase 0 全门禁实测数据表、4 项冻结架构决策、5 项明确未验证边界与 Phase 1 路线图。 |

---

## 3. 已验证实测数据（基线 `0686d6b` / `5f59a88`）

详细数据与决策依据见 [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md)，核心实测摘要如下：

- **编译、静态检查与测试矩阵**：
  - **Windows x64**（`rustc`/`cargo 1.97.1`，MSVC `14.44.35207`，WebView2 `159.0.4402.78`）：`cargo test --workspace --locked` **60/60 通过**；`cargo clippy --workspace --all-targets --locked -- -D warnings`（默认与 `--all-features`）**0 警告**；`meapet-live2d-sys --release --features cubism` 真实 WGL `500×700` FBO 通过（`canvas=5000×7000`，`pma_violations=0`，`frame_diff_pixels=46719`）。
  - **WSL2 Ubuntu 26.04**（`Rust 1.97.1`）：`cargo test --workspace --locked` **103 passed, 0 failed, 1 ignored**（`pump::tests::live_init_configure_cleanup` 手动 L3）。
- **Windows Release 制品体积**：
  - `meapet-pet-window.exe` 默认（PNG/WebP + IPC，无 Cubism）：**`1.350 MiB`**（`1,415,168` B）
  - `meapet-pet-window.exe` `--features live2d`（静态链接 Cubism Core）：**`1.779 MiB`**（`1,865,216` B）
  - `meapet-panel.exe`（Tauri v2 静态前端，零 `node_modules`）：**`8.562 MiB`**（`8,977,920` B）
  - `gate4_tts_poc.exe`（`meapet-tts` + `meapet-audio`）：**`1.025 MiB`**（`1,074,688` B）
- **Windows Release 运行指标**：
  - **Gate 1 静态立绘**（`mea01A_001.webp`，`240×477`）：启动 `86 ms`，Working Set **`14.62 MiB`**（< 40 MiB），Private `4.52 MiB`，空闲单核 CPU **`0.0%`**（< 2%），`WM_NCHITTEST -1/1` 与跨进程 `WindowFromPoint` 穿透、零黑边、无 `WM_MOUSEMOVE` 右键全部通过。
  - **Gate 2 Live2D**（`mea.model3.json`，`360×504`，精确 `5000×7000` 5:7 比例）：60 FPS 实测 **`57.75 FPS`**（`2.94 ms/f`，WS `349.93 MiB`，CPU `20.002%`）；30 FPS 实测 **`29.02 FPS`**（`3.32 ms/f`，WS `339.83 MiB`，CPU `14.373%`）；`max_rgb_exceeding_alpha=0`，纯白/纯黑双背景零白黑边；坏模型配置回退静态立绘（WS `14.83 MiB`，CPU `0.0%`）。
  - **Gate 3 双进程 IPC 与面板**：25× Named Pipe Ping（nearest-rank）**`p50=0.021 ms / p95=0.029 ms / max=0.198 ms`**（<< 10 ms）；双击唤起面板可见 `310 ms`，二次双击 `ShowPanel` 去重不重复拉起；面板打开时内存 `~135.6 MiB`（`30.97` 主进程 + `104.66` WebView2 子进程），关闭后释放回 `0 MiB`；中文 UTF-8 提交往返无损。
  - **Gate 4 音频与 TTS**（WASAPI `扬声器 (Realtek(R) Audio)`）：`sherpa-onnx` v2.0.1（`8 kHz`，174 说话人）合成 `4615 ms` 耗时 **`152 ms`**（`RTF=0.033`）；`vits_infer.py --serve`（`vits_ft` Python 3.8.20，`22050 Hz`）热复用第二轮 **`330–367 ms`**（`RTF=0.081–0.084`）；两路音频均实播验证 `0/25/60/100/10%` 实时音量、150 ms 回声门控与 **`0.024 ms`** `stop()` 中断，退出零孤儿进程。
- **WSL2 Ubuntu 26.04（Debug 构建）**：
  - 无头 Sway 1.11 Wayland 验收：`PASS: static alpha, transparent click, drag and opaque right-click`（`drag_end origin=(180, 170)`，启动 `374 ms`）。
  - Unix Socket IPC：`meapet-protocol` 100× `p50=0.092 / p95=0.165 / max=0.392 ms`；`ipc_e2e` 25× `p50=0.116 / p95=0.191 / max=5.849 ms`。
  - WSLg X11 静态立绘（`240×477`）：`startup=371 ms`，WS `18.52 MiB`，`idle_cpu=0.4%`；Mesa 软件 EGL Live2D（`360×504`，30 FPS）：实绘 `106` 帧（`28.05 FPS`，`22.56 ms/f`，`pma_violations=0`，软件 EGL + debug 导致 WS `489.07 MiB`、CPU `103.2%`）。
- **明确未验证边界（勿夸大）**：实体 Linux 桌面环境（GNOME/KDE/Sway/Hyprland/Niri 硬件 GPU）与 Linux release 基准及 Linux `cargo-clippy`；微软拼音 / `fcitx5` / `ibus` 物理键盘候选框实打；Wayland 聊天气泡离屏叠加实现；多座席/多显示器混合 DPI 缩放与异步关闭竞态；Live2D 活跃态 `~340–350 MiB` 内存相对静态立绘的开销权衡。

---

## 4. 下一步：Phase 1 MVP 启动清单

按 [`docs/rewrite-plan.md`](docs/rewrite-plan.md) §2–§5 与 [`docs/adr/0001-phase0-poc.md`](docs/adr/0001-phase0-poc.md) §6 推进，先做严格无 UI 的业务基座，再接入后端与双壳产品集成：

1. **阶段 1A — 无头核心数据结构、配置与记忆基座（优先启动）**：
   - **`crates/meapet-protocol`**：补齐统一分段回复契约 `ReplySegment`（必填 5 字段：`display_text`、`voice_text`、`voice_language`、`mood`、`tts_style`，显式空 `tts_style` 合法）与 BCP-47 语言别名归一化表（对照旧仓 `meapet/conversation/types.py`）。
   - **`crates/meapet-config`**：实现干净的 `ConfigV2`（`schema_version = 2`）、`$ENV_VAR`/`${ENV_VAR}` 占位符解析（回写磁盘绝不展开明文密钥），以及旧版 `config.json` v1 → v2 无损迁移器（迁移前自动备份 `config.v1.bak.json`，对照旧仓 `config.example.json`）。
   - **`crates/meapet-memory`**：直读兼容旧版 `mea_memory.db` Schema v6（升级前自动备份 `mea_memory.db.bak.<timestamp>`）、2048 维稀疏哈希（`h = (h * 31 + ch as u32) & 0xFFFF_FFFF; idx = h % 2048`）+ `jieba-rs`（词权重 `1.0` + 单字 `0.5` + L2 归一化）、好感度 7 档（`0/10/30/50/70/85/95`，日上限 `15`）、`file_attachments` 仅存 `[{file_name, sha256}]`、定期清理超过 30 天的 `summarized = 1` 历史行（对照旧仓 `meapet/memory/db.py`）。
   - **`crates/meapet-conversation`**：分段协议流式解析、句级切片，以及用单一 `CancellationToken` / `GenerationToken` 贯穿对话、TTS 与气泡呈现队列的状态机（TTS 失败立即回退纯文本气泡，绝不阻塞）。
2. **阶段 1B — 后端与控制通道（严格无头）**：
   - **`crates/meapet-direct`**：OpenAI Chat/Responses、Anthropic Messages、Ollama SSE 流式客户端。
   - **`crates/meapet-agent`**：Agent Link v1 WebSocket（严格对照 [`docs/agent-link-v1.md`](docs/agent-link-v1.md)）。
   - **`crates/meapet-mcp`**：Companion MCP Streamable HTTP（4 工具、默认仅监听 `127.0.0.1`、单 IP 白名单、Bearer/mTLS，对照 [`docs/backend-and-control.md`](docs/backend-and-control.md)）。
   - **`crates/meapet-tts`**：补齐 MiMo 云端 TTS，并与 `sherpa-onnx`、`vits_infer.py --serve` 统一在策略路由下。
3. **阶段 1C — 运行时与双壳产品闭环**：
   - **`crates/meapet-core`**：`AppRuntime`、事件总线与聚合 `--doctor --doctor-format json`。
   - **`apps/meapet-desktop`** + **`apps/meapet-panel`**：接入托盘、透明气泡（Windows/X11 原生浮窗，Wayland 走 `meapet-layer-shell` 离屏叠加）、配置向导、真实对话时间线、记忆 CRUD 与开发者诊断面板。

**Phase 0 快速回归命令（Windows PowerShell）**：

```powershell
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

---

## 5. 关键约束与开发纪律

- **绝不修改旧仓库**：`d:\githb\mea-pet-public` 仅作只读参照与本机外部测试素材源；测试 SQLite 迁移/查询务必先复制副本，绝不触碰真实记忆库与私有 `config.json`。
- **严禁提交重资产与敏感数据**：不得将模型权重（`.onnx`/`.pth`/`.ckpt`/`.moc3`）、立绘、音频缓存、`*.db*`、`config.json`、`third_party/CubismSdkForNative/`、`node_modules/` 或本地日志提交进 Git。
- **日志与隐私红线**：普通日志严禁写入 API Key、认证头、推理内容、聊天原文、内部工具参数/结果或截图内容。
- **保持核心无 UI 依赖与单一取消令牌**：严禁把 `winit`/`tauri`/OpenGL/WebView 渗入核心业务 crate；所有异步回复、TTS 与气泡必须受同一 `GenerationToken`/`CancellationToken` 约束，禁止迟到结果串台。
- **不要重写 PyTorch / 多语言 G2P**：VITS / GPT-SoVITS 继续通过外置常驻 `vits_infer.py --serve` 子进程（本机验证环境 `C:\Users\JOYCEPC\.conda\envs\vits_ft\python.exe`）调用；保持 `scripts/wayland-smoke.sh` 为 LF 行尾。
- **本地提交纪律**：当前无远端仓库，除非用户明确要求，切勿 `git push`；继续保持无造假绿与如实披露未验证边界的工程标准。
