# MeaPet Windows 开发说明

Python 对照版本是 NekoHome-Studio/mea-pet-public 的 `592ca2c`，Rust 基线是 suan-11/mea-pet-rs 的 `dd1f26b`。当前分支为 `dev/rust-plugins`。两个仓库保留各自的 Git 历史。开发脚本读取原版配置样例做迁移测试，从原版目录复制立绘、分区录音和参考音频。可执行程序从自身目录查找资源。

## 在本机启动

双击 Rust 仓库里的 `启动开发版.bat`。首次没有可执行文件时会先构建。已编译的桌宠、面板和插件管理器位于 `target/debug`。改动 Rust 或面板代码后先关闭运行中的开发版，再构建一次。

在 Rust 仓库根目录使用 PowerShell 执行下列命令。

```powershell
.\scripts\dev.ps1 build
.\scripts\dev.ps1 test
.\scripts\dev.ps1 doctor
.\scripts\dev.ps1 run
```

脚本优先使用相邻 `.dev` 目录内的 Rust、MinGW、CMake 和 Ninja。其他机器可使用自己的 Rust 和本机构建工具。开发数据在仓库内的 `.dev-data`，已排除出 Git。直接启动 `target/debug` 下的程序会使用系统用户数据目录。调试旧数据时请使用副本，配置和 SQLite 数据库可能自动升级。

## Windows 独立版

本机的 `../MeaPet-Live2D/meapet-desktop.exe` 可直接运行，默认启用原版 Live2D 模型与中文 Mea VITS。旧目录 `../MeaPet-Native` 保留。双击桌宠打开控制面板。该目录内是开发构建，只用于本地验收。面板依赖本机的 Microsoft Edge WebView2 Runtime，随包提供加载库。默认聊天接入本机已有的 Ollama 服务和 `qwen3.5:4b`，服务地址为 `http://127.0.0.1:11434`。如果本地服务未运行，可以在面板改用其他已配置的模型。麦克风、唤醒词、屏幕观察和联网点击反馈保持关闭。原有开发配置不变。

使用已准备好的本地资源创建另一份独立目录并执行集成检查。目标目录必须尚不存在，以免影响已有配置和记忆。

```powershell
.\scripts\portable.ps1 -Destination ..\MeaPet-Check -OllamaModel qwen3.5:4b
.\scripts\verify-native.ps1 -BinDir ..\MeaPet-Check
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Check -Live2D -Panel -OllamaModel qwen3.5:4b
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Check -Window
.\scripts\test-native.ps1 -BinDir ..\MeaPet-Check -Engine gpt_sovits -Language jp
.\target\debug\meapet-desktop.exe --config ..\MeaPet-Check\config.json --precache-interactions
```

检查脚本使用独立的临时目录和命名管道，将 PATH 限制为 Windows 系统目录，禁用扬声器，并检查三处分区 WAV 和真实语音合成。`-Live2D` 验证动作、表情和同进程切换，`-Panel` 额外验证实际控制面板的启动和退出，`-Window` 单独验证静态立绘，`-OllamaModel` 验证本机聊天。缓存命令只调用本地引擎，生成原版 8 条中日文互动语音中当前语言对应的版本，已有缓存会跳过。分区自定义 WAV 放在配置所在目录的 `voice_cache/upper`、`lower_left`、`lower_right` 子目录。

## 离线模型与依赖

Rust 工作区构建和桌宠运行均无需 Python。训练权重需要事先转换。首次准备 Mea VITS 和 GPT-SoVITS ONNX 时用过独立的 PyTorch 导出环境。一次性导出工具在本机 `../.dev/convert_mea_gsv.py`，独立包无需安装该环境。Git 不包含大型模型、原版素材、第三方 DLL 和外部推理程序。单独克隆源码后需要另外准备这些资源。`scripts/stage-native.ps1` 列出了本机缓存到程序目录的复制关系，缺失的可选模型不会在启动时自动下载。

- `models/mea-vits` 来自原版 `G_latest.pth`，包含 ONNX、音素表和中文词典。保留单说话人，中文多音字和混合语言仍需试听。旧 `vits`、`vits_subprocess` 配置会迁移为 `vits_onnx`。
- `sherpa-onnx` 使用 [sherpa-onnx v2.0.1](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.1) 的 Windows x64 共享库。输入使用中英 Zipformer、Silero VAD 和 WenetSpeech 3.3M mobile 唤醒词模型。默认唤醒词为梅尔，需手动打开语音和唤醒两个开关。
- `gpt-sovits` 使用 [Rust 推理程序](https://github.com/bailu-dev/gpt-sovits-onnx-rs/tree/124b4d3eed74f5a0c927790acfb3235039324d0d) 的 `gpt_sovits_demo` 和 ONNX Runtime。推理用的四张图来自原版 `mea_pro-e50.ckpt` 和 `mea_pro_e24_s13704.pth`。通用前端和特征提取模型来自 [V2Pro-mobile](https://huggingface.co/mikv39/gpt-sovits-onnx-custom/tree/main/V2Pro-mobile)，日语使用 [NAIST-JDic](https://github.com/jpreprocess/jpreprocess/releases/tag/v0.15.0)。中日参考音频取自原版 `GPT-Sovits` 下的 normal、soft 和 clam 三组。手动指定参考音频时优先用自定义配置。每次生成会启动独立 Rust 进程，首次载入和长句可能较慢。微调模型的中文朗读可能出现重复、漏字和发音错误，中文建议继续使用 Mea VITS。对外分发前须核对模型、音频和素材的许可。
- 本机 `dev.ps1` 检测到 `../.dev/CubismSdkForNative-5-r.6` 时启用 `meapet-desktop/live2d`，Windows GNU x64 运行时使用 `Live2DCubismCore.dll`。其他位置可设置 `MEAPET_CUBISM_SDK_DIR`。需自行从 [Cubism Native SDK 官网](https://www.live2d.com/en/sdk/download/native/) 取得 SDK。无 SDK 时可构建立绘模式。当前独立包脚本要求已有完整 SDK 和原版模型。
- 点击反馈默认只用本地素材。另两路需要在向导勾选启用与同意并设置权重。古诗词可用一言和维基文库，检索改写使用 Tavily 和直连模型。网络取文有 8 秒预算，失败时回退，检索改写不带聊天记录。

## 验证插件独立更新

在面板的「诊断与控制」中选择「安装插件」，打开 `examples/plugins/greeting-1.json`。点击桌宠上半部，气泡会显示「欢迎回来！」。随后点插件旁的「更新」，选择 `greeting-2.json`。等待点击冷却结束，再点同一位置，会出现「欢迎回来！今天过得怎么样？」。点「回滚到 1.0.0」即可恢复。录音和字幕优先于插件，已有录音的部位不会出现替换文本。

也可以用命令行完成同一流程。以下路径以 Rust 仓库为起点。

```powershell
.\scripts\dev.ps1 plugins install examples/plugins/greeting-1.json
.\scripts\dev.ps1 plugins update greeting examples/plugins/greeting-2.json
.\scripts\dev.ps1 plugins list
.\scripts\dev.ps1 plugins rollback greeting
.\scripts\dev.ps1 plugins disable greeting
.\scripts\dev.ps1 plugins enable greeting
.\scripts\dev.ps1 plugins remove greeting
```

命令行的 install 和 update 也接受 HTTPS 地址，最后一个参数必须是从可信渠道取得的 SHA-256。哈希只验证字节一致性。当前没有发布者签名、自动发现新版本或后台自动安装。主程序更新检查独立读取 Rust 仓库的 Release 元数据，不会覆盖插件、配置或记忆库。

### 互动规则 API 1

- 每个文件最多 64 KiB。顶层只接受 `api`、`id`、`version`、`reactions`。不执行脚本或动态库。
- `id` 为 1 到 64 个小写 ASCII 字母、数字、短横线或下划线。版本使用 SemVer，不接受构建元数据。更新要求 ID 一致且版本严格升高。
- `reactions` 可含 1 到 128 条规则。每条指定 `zone`（upper、lower_left 或 lower_right）、`text`（最多 160 个字符）和 `mood`（最多 32 个小写字母或下划线）。同一部位的规则按插件 ID 和文件内顺序排列，使用点击序号轮换。
- 插件保存在配置目录的 `addons/plugins.db`。安装、升级和回滚使用 SQLite 事务。升级保留启停状态和一个可回滚版本。回滚后历史槽清空。卸载会移除该插件的当前及历史版本。数据库不可用时保留内置互动。

## 语音包

```powershell
.\scripts\dev.ps1 plugins onnx
.\scripts\dev.ps1 plugins vits <本地压缩包或HTTPS地址> <可信SHA256>
```

ONNX 使用 Python 原版固定的 AISHELL-3 包和 SHA-256，也可用 `onnx 文件路径` 离线安装。VITS 安装包的 ZIP 根目录须包含非空的 `model.onnx`、`tokens.txt`、`lexicon.txt`。可选文件为 `speakers.txt`、`README.md`、`LICENSE`。安装器拒绝其他文件。校验完成后按哈希在 addons 下并排安装，命令输出模型目录。将对应目录填入控制面板的 ONNX 或 Mea VITS 设置。

## 尚需验收

本地语音合成和识别可使用离线样本测试。实际听感、麦克风及唤醒效果，原版 GPT 微调音色和中日文读音，外部账号和线上服务，Linux 桌面及发布更新流程均须单独验收。当前暂停新增插件功能。旧交接文档中的 Python 语音子进程说明仅代表上游历史版本。
