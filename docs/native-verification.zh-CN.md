# Windows 原生版验收记录

本次验收以原版 `592ca2c` 和 Rust 基线 `dd1f26b` 为对照。代码修改保留在本地工作区。启动方式和模型来源见[开发说明](development.zh-CN.md)。

本次独立包目录是 `../MeaPet-Live2D`。旧目录 `../MeaPet-Native` 不受影响。当前为本地开发构建。

## 已验证

| 项目 | 本机结果 |
| --- | --- |
| 构建与隔离 | Windows x64，独立目录约 2.57 GB。仅保留 Windows 系统 PATH 运行集成检查。独立目录中没有 Python 解释器、脚本、扩展、字节码或训练权重。 |
| GPT-SoVITS 导出 | 从原版 GPT 第 50 轮的 295 个张量和 SoVITS 第 24 轮第 13704 步的 678 个张量生成 4 个 FP32 ONNX 文件。检查通过，原始权重和导出图的 SHA-256 见 `models/gpt-sovits/mea-weights.json`。 |
| Live2D | Cubism Native SDK 5-r.6，Windows GNU x64 动态链接。原版模型画布 5000×7000。离屏 500×700 渲染有 48,357 个不透明像素，检测到 46,916 个变化像素，没有预乘透明度异常。 |
| 窗口与动作 | 实际 Win32 分层窗口加载原版模型并执行 Idle、Angry。该模型无独立表情文件，情绪由动作映射实现。通过保存配置，在同一进程、同一 IPC 连接上从 Live2D 切到静态立绘再切回，两次均成功应用表情。 |
| 静态立绘和互动 | 已配 260 张原版 WebP、23 条录音。测试了好奇、开心、默认差分，三个点击区域均返回 WAV。中文 VITS 互动缓存首轮生成 8 条，重复执行跳过已有文件。 |
| 聊天与语音 | Ollama 服务配合 `qwen3.5:4b`，窗口切换后收到包含音频的最终气泡与完成事件。补测了流式回复只有显示文本时的本地配音。中文默认使用原版 Mea VITS。GPT-SoVITS 使用原版中日参考音频实测出声，日语两次均生成 3.90 秒音频，合成分别耗时 35.02 和 20.40 秒。 |
| 音频设备 | 用静音 PCM 在实际输出设备完成播放、音量步进、回声门控和中途停止测试。没有修改系统音量。 |
| 语音输入 | 中英 Zipformer 对离线中文样本识别为「你好今天过得怎么样」。Silero 和唤醒模型通过原生加载及静音测试。未用麦克风录音。 |
| IPC | 添加首轮 Ping 协议握手，拒绝错误应答。保留原来 25 ms 最大延迟门槛，单独连续 5 轮各 100 次往返均通过，测得最高 3.966 ms。 |
| 诊断和面板 | 独立包配置副本的 `--doctor` 返回 `overall_ready=true`。补齐 `WebView2Loader.dll` 后，在隔离的 PATH 下启动 Tauri 面板，面板与主程序均以状态码 0 退出。 |
| 工程测试 | 带 Live2D 的 Rust 工作区串行测试共 185 项，通过 185 项，无跳过。另通过不启用 Live2D 的桌宠编译检查。包含真实语音输入模型、原版配置迁移、流式回复、IPC、记忆、语音和渲染等测试。 |

## 转换与复核

本机一次性导出使用独立 PyTorch 环境及 `../.dev/convert_mea_gsv.py`。保存了 GPT-SoVITS 源码版本 `04a44eb977586645f33594b72af13a035a2056c6`，Rust 推理端版本 `124b4d3eed74f5a0c927790acfb3235039324d0d`。训练权重严格加载后导出 T2S 编码器、首步解码器、后续步解码器以及 VITS，使用 ONNX 检查器和推理端的 v2Pro 非流式模型校验工具复核。程序运行时仅使用原生程序、动态库和转换资源。

在 Rust 仓库根目录执行 `.\scripts\verify-native.ps1`，将本机原始权重和独立包与 `docs/mea-v2pro.json` 中记录的本次导出摘要逐项比较，同时比对 Live2D 素材并排查旧版通用合成图残留。该检查只验证已记录的导出结果。重新导出产生不同字节时需另行核对。

## 仍需验收

- 中文 GPT-SoVITS 在不同参考录音下出现漏字、重复和错读。日语样本自动回听也存在少量文字偏差。语音识别有误差，仍需人工试听。中文默认使用 Mea VITS，多音字和混合语言仍需检查。
- Windows GNU 链接面板时有重复资源清单警告。尚未验收干净 Windows 环境安装、Linux 会话、Wayland 定位和跨平台发布升级。
- 未验证扬声器听感、实际麦克风、唤醒距离和真实环境回声抑制。未使用真实外部账户测试 QQ、Agent、云模型及云端语音。联网点击反馈没有发出实际请求。
- 原版功能全量验收仍未完成，暂停插件开发。

## 重跑本机语音测试

以下命令在 Rust 仓库目录运行，沿用本机已有模型和测试 WAV。语音输入文件可替换为其他已知内容的单声道 WAV，需同步修改期望文字。

```powershell
$env:MEAPET_TEST_SHERPA_LIB=(Resolve-Path target/debug/sherpa-onnx/sherpa-onnx-c-api.dll).Path
$env:MEAPET_TEST_ASR_DIR=(Resolve-Path target/debug/models/voice_asr).Path
$env:MEAPET_TEST_SILERO_VAD=(Resolve-Path target/debug/models/voice_vad/silero_vad.onnx).Path
$env:MEAPET_TEST_KWS_DIR=(Resolve-Path target/debug/models/voice_kws).Path
$env:MEAPET_TEST_ASR_WAV=(Resolve-Path ../.dev/gsv-real.wav).Path
$env:MEAPET_TEST_ASR_EXPECT='你好'
$env:RUST_TEST_THREADS='1'
.\scripts\dev.ps1 test
.\scripts\verify-native.ps1
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Live2D -Live2D -Panel -OllamaModel qwen3.5:4b
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Live2D -Window
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Live2D -Engine gpt_sovits -Language jp
cargo run --offline --locked -p meapet-audio --example audio_smoke -- --silent
```
