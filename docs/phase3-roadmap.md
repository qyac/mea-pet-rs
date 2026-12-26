# Phase 3 演进与未迁移能力路线图

> **记录日期**：2026-12-26  
> **前提基线**：Phase 0（冻结）、Phase 1 MVP、Phase 2 生态基座与全仓 18-crate 审计已全部完成（详见 [`docs/adr/0003-phase2-ecosystem-and-audit.md`](adr/0003-phase2-ecosystem-and-audit.md)）。  
> **状态**：**Phase 3A / 3B / 3C 与 Memory v2 记忆系统重构已全部实现并在 Windows x64 验证通过**（详见 [`docs/adr/0004-phase3-completion.md`](adr/0004-phase3-completion.md) 与 [`docs/adr/0005-memory-v2.md`](adr/0005-memory-v2.md)；Linux 实机回归待配备常驻 `rustc` 的 Linux/WSL2 环境）。

---

## 1. 范围决策与明确排除项

1. **记忆系统不按旧版迁移（已作为独立专项 Memory v2 完成重构）**
   - 原阶段保留对旧版 `mea_memory.db`（Schema v6）的兼容读写能力，**不照搬**旧版 Python 仓库中的 LLM 自动记忆摘要流水线与旧记忆编辑交互；
   - 已于 [`docs/adr/0005-memory-v2.md`](adr/0005-memory-v2.md) 完成新一代 Memory v2 重构（Schema v6 → v7 自动备份无损升级、FTS5 + 可选稠密向量 RRF、睡眠期整理与分域隐私隔离）。
2. **按架构永久淘汰 / 外置的能力**
   - PyTorch / VITS / GPT-SoVITS 推理内核与多语言 G2P 继续通过外置常驻子进程调用，不在 Rust 中重写；
   - 旧 PyQt5 胶水层（11-Mixin、`qpa_guard` 等）已由原生 `winit` + Tauri v2 双壳替代；
   - 立绘、Live2D 模型与语音权重等重资产继续保持外部加载，不进入代码仓。

---

## 2. Phase 3A — 桌宠手感与桌面交互体验（优先方向 1）

1. **身体分区摸头 / 点击反馈与预录互动语音**（对照旧仓 `meapet/click_feedback/`、`desktop/interaction.py`）
   - 在 `meapet-pet-window` / `meapet-desktop` 中增加不透明区域命中后的身体分区判定（上区 / 左下 / 右下）；
   - 按分区随机触发外部 `interaction_voices/` 预录语音播放、短气泡台词、表情/动作响应与好感度互动反馈（受 `EchoGate` 与冷却节流保护）。
2. **窗口状态持久化**（对照旧仓 `meapet/window_state.py`）
   - 持久化并恢复桌宠上次关闭时的屏幕坐标、窗口缩放尺寸与待机穿透状态（多显示器坐标越界时自动夹回可视工作区）。
3. **桌宠快捷交互与 Live2D 视口微调**（对照旧仓 `menu_window.py`、`status_panel.py`、`live2d_viewport_editor.py`）
   - 补齐桌宠本体右键菜单与轻量状态指示；
   - 在面板中提供 Live2D 缩放/偏移/帧率可视化调节并实时同步到 `meapet-pet-window`。

---

## 3. Phase 3B — 语音输入闭环、附件与主动观察（优先方向 2）

1. **语音输入完整闭环（ASR + 实时录音接线）**（对照旧仓 `meapet/voice/engine.py`、`desktop/voice_mixin.py`）
   - 在 `meapet-voice` 现有 Silero VAD / KWS / Win32 PTT / `EchoGate` 基座上补齐 **ASR 语音转文字**（`sherpa-onnx` 离线 SenseVoice / Whisper 或云端 ASR 接口）；
   - 在 `meapet-core` 与 `meapet-desktop` 接通 `cpal` 实时麦克风流 → `EchoGate` 播放期消回声 → VAD/KWS/PTT 触发分段 → ASR 转写 → 自动提交对话回合，并在面板与气泡呈现收音状态。
2. **聊天输入框图片 / 文件附件链路**（对照旧仓 `desktop/chat_input.py`）
   - 在 `meapet-panel` 输入栏支持附带图片/文件 chips；
   - 遵循隐私红线：`conversation_turns.file_attachments` 仍仅存 `[{file_name, sha256}]`，不落盘文件内容；
   - 将内存图片直传 Direct 多模态消息、Hermes `image.attach_bytes` 与 OpenClaw `attachments`。
3. **主动看屏观察器（Watcher）与框选区域截图 UI**（对照旧仓 `meapet/watcher/`、`watch_ctrl.py`、`capture_selection.py`）
   - 实现定时看屏观察调度器（默认关闭，遵守 `meapet-vision` 隐私锁与 `allow_cloud` 门禁，仅在空闲非对话期温和搭话）；
   - 为 `CaptureScope::Region` 补充全屏半透明鼠标拖拽选区 UI。

---

## 4. Phase 3C — 完整向导、TTS 进阶与跨平台收尾（后续跟进）

1. **完整版 `meapet-panel` ConfigV2 配置向导**（对照旧仓 `wizard/`、`config/providers.py`、`desktop/disclaimer.py`）
   - 厂商预设一键填充、OneBot 全 4 传输与 Hub 参数表单、Vision 中转地址/模型配置、TTS 模型路径选择器、连通性/试听测试按钮，以及付费渠道提示。
2. **TTS 进阶管线**（对照旧仓 `meapet/tts/translation.py`、`tts/engines/gsv.py`、`onnx_voice_pack.py`、`vits_pack.py`）
   - 跨语种自动翻译配音（如中文回复译为日文送 VITS）、GPT-SoVITS 独立引擎封装与离线语音包安装/管理。
3. **外围功能与 Linux 实机闭环**
   - Wayland 贴片坐标定位校准（`fidus_channel.py` / `fidus_position.py`，待 Linux 端补齐）与只读自动更新检查（`update_check.py` / `update_policy.py`，已迁移）；
   - Linux 系统托盘（`StatusNotifierItem` / DBus）；
   - 在具备常驻 `rustc` 的 Linux / WSL2 环境中完成全仓 `cargo test`、Wayland `meapet-layer-shell` 透明气泡与 `scripts/wayland-smoke.sh` 真机回归。

---

## 5. 独立专项：记忆系统重构（已完成 — Memory v2）

- **当前状态**：已完成落地并通过全仓 `157/157` 测试与严格 Clippy 验证，详见 [`docs/adr/0005-memory-v2.md`](adr/0005-memory-v2.md)。
- **核心落地**：SQLite Schema v6 → v7 自动备份无损升级、`jieba-rs` FTS5 + 可选 OpenAI/Ollama Embedding RRF 混合检索、Prompt Cache 友好多轮注入、双时间线软失效、核心档案 / 角色每日日记 / 世界书 / 时效惦记事项、睡眠期异步整理、Markdown 导出、OneBot 群聊与 Watcher 严格隐私隔离，以及面板 5 子视图“伴侣记忆本”。
