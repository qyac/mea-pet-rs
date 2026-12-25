# MeaPet Rust 交接 · 2026-12-26 00:02（UTC+8）

## 1. 当前总目标与验收标准

接续 Windows / Linux 桌宠 Rust 重写，先完成 Phase 0 五道门禁与可复跑的实测 ADR，再实现从面板输入、后端回复、气泡和语音到本地记忆的 Phase 1 闭环，要求透明像素穿透、实体可拖拽、右键双击可用、静态空闲单核 CPU < 2%、RSS < 40 MiB、IPC p95 < 10 ms、中文 IME 实打验证、Live2D 与语音有真实运行数据且缺失时诚实降级。

本轮起点为 main / 771e560（上一 Agent 的 Gate 4 提交）。工作区最初干净，本轮改动均在本地，尚未 commit / push。原始交接文件原样保存在 [docs/rewrite-plan.md](docs/rewrite-plan.md)，和 `git show 771e560:HANDOFF.md` 内容相同。先读该文件的已确认决策与下列相关文件。初始清单中的 Step 0 和 Gate 1–4 的实现已存在，不要从零重写。用户要求每会话约 78–80 轮或 180K–200K 上下文时写这五节并停下。

## 2. 已完成改动清单

| 路径 | 关键改动 |
| --- | --- |
| `crates/meapet-audio/src/lib.rs` | `WavInfo`、`parse_wav_info` 和 `parse_wav_duration_ms` 按 fmt/data、声道、块对齐处理 PCM 与浮点 WAV，跳过 fact 等元数据，拒绝截断和空帧。 |
| `crates/meapet-tts/src/sherpa.rs` | `SherpaApi::load_from_candidates` 用原生绝对路径解决正斜杠 DLL 加载失败，明确指定的路径优先且不偷偷换库。区分 LoadFailed / MissingLibrary，校验 2.0.x ABI 与 speaker ID。 |
| `crates/meapet-tts/src/vits_subprocess.rs` | `VitsServeClient::probe` 会等待 ready，`probe_paths` 只报告 PathsChecked，Windows 隐藏子进程控制台。解析实测采样率与样本数，避免把子进程返回的原始错误内容写进报告。 |
| `crates/meapet-tts/src/bin/gate4_tts_poc.rs` | 支持 `--doctor --doctor-format json`。两轮 VITS 分别统计，复查 PID，第二轮失败保留首轮结果。显式要求合成却失败时非零退出，诊断模式读 JSON 状态。 |
| `crates/meapet-tts/tests/gate4.rs` | 新增四项进程级回归，覆盖指定模型缺失、坏库、未就绪退出、16 kHz 浮点 WAV 和第二轮失败。 |
| `crates/meapet-layer-shell/src/lib.rs` | `InputRect`、`PointerEvent`、`LayerSurface::set_input_rects/listen`，保留旧 C ABI 的默认整窗行为。 |
| `crates/meapet-layer-shell/src/state.rs` | 在 crate 内共享 `refresh_input_region`。 |
| `crates/meapet-layer-shell/src/wayland.rs` | `LayerCtx` 缓存轮廓和发送端，`WaylandData` 绑定 wl_seat/wl_pointer，按 surface handle 和 epoch 转发移动、按键、离开、关闭。热插拔后立即 flush，静态窗口也能收到鼠标。 |
| `crates/meapet-pet-window/src/lib.rs` | `run_pet_window` 在创建 winit 循环前探测 layer-shell，缺失时显式选 X11。新增 LayerPointer 事件、`layer_pointer`、共用 `handle_button`，让实际图层事件进入原有手势状态机，补局部视线跟随与退出清理。移除 SubmitChat 日志原文。 |
| `crates/meapet-pet-window/src/platform/mod.rs` | `attach_backend` 按真实显示句柄选后端。 |
| `crates/meapet-pet-window/src/platform/wayland.rs` | `wait_for_size` 首帧与尺寸变更等待 configure，`set_silhouette` 用像素遮罩构造输入区域，连接手势。 |
| `crates/meapet-pet-window/src/platform/x11.rs` | 复用 BGRA 缓冲，只在遮罩变化时重设 XShape。 |
| `crates/meapet-pet-window/src/renderer.rs` | 为 Linux 后端增加 `PetRenderer::listen`。 |
| `crates/meapet-layer-shell/examples/headless_pointer.rs`、`scripts/wayland-smoke.sh` | 隔离的 headless Sway 测试，动态生成透明 PNG，grim 只检查测试会话像素，在该会话用虚拟鼠标验证穿透、拖拽与右键退出。 |
| `docs/rewrite-plan.md`、`HANDOFF.md` | 原始方案归档，根文档换成本次进展。 |

另有 Tauri 在 WSL 构建时自动生成的未跟踪 `apps/meapet-panel/src-tauri/gen/schemas/linux-schema.json`。原仓已跟踪其他平台 schema，先检查仓库策略，避免误提交生成物。Windows 诊断、Linux 构建和测试日志在已忽略的 `target/`。WSL 依赖在 Ubuntu 用户目录 `~/.cache/meapet-rs`，没有覆盖全局工具链。

## 3. 已运行验证与真实结果

- Windows x64 MSVC，Rust 1.97.1，`cargo test --workspace --locked` 通过 59 项，0 失败。含 25 次 Ping 和中文 UTF-8 命令的真实进程 IPC 测试，p95 断言通过。见 `target/handoff-test.log`。最后一次 Linux 专用 flush 与测试 helper 调整后又单独复编并验证了 Linux。Windows 默认不含 Cubism。初始 `cargo clippy --workspace --all-targets --locked -- -D warnings` 通过，尚未重跑改动后的全量 Clippy。初始 `cargo fmt --all -- --check` 已有 17 个文件差异，见 `target/baseline-fmt.log`。只格式化了新增的 Rust 测试和 example，`git diff --check` 已无空白错误。
- Windows 设置 `$env:MEAPET_LIVE2D_MODEL='D:/githb/mea-pet-public/live2d/model/mea_live2d/mea.model3.json'` 后，`cargo test -p meapet-live2d-sys --release --features cubism --locked -- --nocapture` 真实离屏渲染通过。原始输出 `canvas=(5000x7000), fbo=500x700, opaque=48334, center_opaque=38037, pma_violations=0, frame_diff_pixels=46719`，见 `target/cubism-win.log`。没有据此宣称窗口 FPS 达标。
- Windows `cargo build -p meapet-tts --release --locked` 后运行下面的联合测试。见 `target/real-tts.json`。Sherpa 2.0.1，174 个说话人，8 kHz，37759 样本，合成 157 ms，音长 4719 ms，气泡 5219 ms。VITS 同一 PID，启动 6837 ms，第一轮 1336 ms / 88576 样本，第二轮 321 ms / 88320 样本，均为 22050 Hz。WASAPI 实播源为 Sherpa，音量 0/25/60/100/10 均按预期，播放和尾延时门控开启，尾延时后释放，stop 0.026 ms，停止后无播放和门控。VITS 此次仅验证合成，单独播放须去掉两个 sherpa 参数再跑。

```powershell
$old = 'D:/githb/mea-pet-public'
$voice = @('--vits-python', "$env:USERPROFILE/.conda/envs/vits_ft/python.exe", '--vits-script', "$old/meapet/tools/vits_infer.py", '--vits-model', "$old/vits_models/G_latest.pth", '--vits-config', "$old/vits_models/finetune_speaker.json")
./target/release/gate4_tts_poc.exe --sherpa-lib "$old/.venv/Lib/site-packages/sherpa_onnx/lib/sherpa-onnx-c-api.dll" --sherpa-model "$old/models/voice_onnx" @voice --smoke-test
```

- WSL2 Ubuntu 26.04 中 `cargo build --locked -p meapet-pet-window --features live2d` 通过，SDK 头文件有编译警告。Linux `cargo test --locked -p meapet-panel` 通过 4 项。初次有 `rust-lld: error: unable to find library -lgdk-3`，已修复本地依赖链接。默认 WSLg 缺少 layer-shell，之前报 `X11ShapeBackend requires Xlib display handle, got Wayland`。修复后直接运行成功，`target/new-x11.json` 记录 debug 200×397 立绘，启动 370 ms，RSS 21.03 MiB，734 ms 窗内单核 0.0%，短样本不代替 release 基准。
- 隔离 Sway 1.11 首次失败 `AssertionError: static frame missing`，随后排查虚拟鼠标拖拽，修复后带 WAYLAND_DEBUG 和不带调试各通过一次，原样输出 `PASS: static alpha, transparent click, drag and opaque right-click`，`drag_end origin=(180, 170)`，右键退出码 0。见 `target/sway-last.log`。这是无头合成器测试，未覆盖实体 Linux、各桌面环境和真实输入法。
- 尚未验收的内容包括 Windows 和 Linux 最终 release 尺寸/帧率/CPU/RSS/精确 IPC 分位数、Linux Live2D 运行、双击唤起与微软拼音、fcitx5、ibus 的组合输入、Wayland 气泡定位。Gate 5 的 `docs/adr/0001-phase0-poc.md` 还没写。现有面板提交仅回执和触发动作，Phase 1 业务闭环未开始。

## 4. 未完成事项与下一步第一条指令

1. **先从工作区根目录执行下列 PowerShell 命令，采集 Windows release 实测。** 先读上面列出的关键代码和 `docs/adr/README.md`，保留现有改动。去掉临时环境变量再跑精灵测试，以免它意外切成 Live2D。记录未开启 live2d 时的二进制大小，再构建可选版本。

```powershell
git status --short
$old = 'D:/githb/mea-pet-public'
$sprite = "$old/sprites/mea01A_001.webp"
$model = "$old/live2d/model/mea_live2d/mea.model3.json"
Remove-Item Env:MEAPET_LIVE2D_MODEL -ErrorAction SilentlyContinue
cargo build --release --locked -p meapet-pet-window -p meapet-panel
Get-Item ./target/release/meapet-*.exe | Select-Object Name,Length
./target/release/meapet-pet-window.exe --sprite $sprite --width 240 --smoke-test > target/win-sprite.json
cargo test --release --locked -p meapet-pet-window --test ipc_e2e -- --nocapture
cargo build --release --locked -p meapet-pet-window --features live2d
./target/release/meapet-pet-window.exe --live2d $model --width 360 --fps 60 --motion Idle:0 --smoke-test > target/win-live2d.json
```

2. **Linux 复测与门禁收尾。** 在 `wsl -d Ubuntu` 里的 Bash 执行下方命令。若从 PowerShell 非交互传脚本，建议 UTF-8 内容先 base64 再通过 `wsl -d Ubuntu -- bash -c "echo $code | base64 -d | bash -s"` 传入，避免嵌套 shell 提前展开变量。检查 Linux Unix Socket IPC 退出、Linux EGL 运行、测试稳定性，视结果修复。复查新增代码格式和 Clippy，修复 `apps/meapet-panel/src-tauri/src/lib.rs` 与 `crates/meapet-pet-window/tests/ipc_e2e.rs` 中分位数索引口径后再记录最终结果。按真实能力填入 ADR 0001，记录双进程、PNG/WebP 默认、可选 Live2D、Wayland 气泡方案及未验证项。

```bash
cd /mnt/d/mea-pet-rs
export MP="$HOME/.cache/meapet-rs"
export CARGO_HOME="$MP/cargo" RUSTUP_HOME="$MP/rustup" CARGO_TARGET_DIR="$MP/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=5
export PATH="$MP/cargo/bin:$MP/deps/usr/bin:$MP/gtk/usr/bin:$PATH"
export LIBRARY_PATH="$MP/deps/usr/lib/x86_64-linux-gnu:$MP/deps/usr/lib:$MP/gtk/usr/lib/x86_64-linux-gnu"
export LD_LIBRARY_PATH="$LIBRARY_PATH:/usr/lib/wsl/lib"
export C_INCLUDE_PATH="$MP/deps/usr/include:$MP/deps/usr/include/x86_64-linux-gnu:$MP/gtk/usr/include"
export CPLUS_INCLUDE_PATH="$C_INCLUDE_PATH"
export PKG_CONFIG_PATH="$MP/deps/usr/lib/x86_64-linux-gnu/pkgconfig:$MP/deps/usr/share/pkgconfig:$MP/gtk/usr/lib/x86_64-linux-gnu/pkgconfig:$MP/gtk/usr/share/pkgconfig"
cargo build --locked -p meapet-pet-window --features live2d
cargo build --locked -p meapet-layer-shell --example headless_pointer
bash scripts/wayland-smoke.sh "$CARGO_TARGET_DIR/debug/meapet-pet-window" "$CARGO_TARGET_DIR/debug/examples/headless_pointer"
cargo test --workspace --locked
```

3. **进入 Phase 1。** 依照 `docs/rewrite-plan.md` 第 2–5 节，先搭无 UI 的 ReplySegment 五字段、配置 v1→v2 与 SQLite v6、会话取消与呈现队列，再串接直连后端、Agent Link、MCP、TTS、桌宠与面板。对照 `docs/agent-link-v1.md`、`docs/backend-and-control.md`、`docs/design-system/` 及旧项目源码。不要将测试回显当成模型回答。先用本地模拟服务或明确授权的本地后端，避免向外部服务发送用户数据。

## 5. 关键约束与已排雷结论

- 旧仓 `D:/githb/mea-pet-public` 仅作参照和本机素材来源，不改旧库、真实配置和真实记忆。先复制测试库，升级前备份，迁移保留环境变量占位符，日志不能出现密钥、认证头、推理、聊天原文、内部工具结果或截图。不得提交模型、缓存、数据库、私有配置、专有 SDK 及本地实测原始报告。旧仓 .venv 带 Sherpa、缺 torch，VITS 用上面列的 vits_ft Python。不要重写 PyTorch/G2P。
- 保持双壳分离、核心无窗口依赖、统一取消令牌。Cubism SDK 已在 `third_party/CubismSdkForNative`，启用特性需该外部目录。当前 Gate 4 报告若两个后端都给，会优先实播 Sherpa。对明确请求却失败的合成，务必检查非零退出及状态字段。
- WSLg 没有 zwlr_layer_shell_v1，选后端必须先于 winit 建窗。静态首帧必须等 configure。无头 Sway 的初始 seat capabilities 为 0，测试需持有虚拟指针。只用 `swaymsg seat seat0 cursor set` 会在抓取时漏 motion。用上面的隔离测试脚本，不要将虚拟输入送到用户桌面。脚本应保持 LF 行尾。已知未测边界包括多座席、多显示器缩放、异步关闭及截获的右键菜单。
- 当前没有远端，没有自动提交。原 agent 最近的 Gate 4 实现和本轮未提交改动要区分，不能用 reset/checkout 擦掉工作区。遵守用户本轮给出的 Pirten 交接规则，下次交接也保留原始方案。
