# 轻录屏开发指南

本文适用于整个仓库。先读 [README.md](README.md) 了解用户操作，再按任务查找对应模块。面向用户的界面、文档和交付说明使用简体中文。保留用户已有的工作，修改范围围绕当前任务。

## 环境与运行

- 每次修改程序后，自动关闭本仓库正在运行的旧测试实例，用 `cargo build --release` 更新固定测试入口 `target\release\qingluping.exe`，确认同目录有可用的精简版 `ffmpeg.exe`，再自动启动新版并核实进程路径和窗口，用户无需手动重开。仅在用户要求打包或发布时生成 ZIP。
- 重启前核对进程路径和运行状态，优先正常退出。关闭主面板可能只是收起到托盘，需确认进程已退出。若正在录制、暂停、合并、恢复或保存，等任务结束再重启，不强制中断，也不关闭仓库外的实例。

- 版本号以 Cargo.toml 的 package.version 为准，设置界面自动显示 v 前缀。用户要求打版本标签时，先按目标版本同步 Cargo.toml 和 Cargo.lock，验证并提交后再为该提交打对应的 vX.Y.Z 标签。

- 项目面向 Windows，使用 Rust 2024、Slint、Windows Graphics Capture、CPAL/WASAPI 和外部 FFmpeg。默认在仓库根目录用 PowerShell 执行命令。
- 依赖版本和功能开关以 [Cargo.toml](Cargo.toml) 与 [Cargo.lock](Cargo.lock) 为准。Slint 使用 winit 后端和软件渲染，视频硬件编码由 FFmpeg 提供。
- 准备 MSVC C++ 构建工具和 Windows SDK。运行时优先使用 EXE 同目录的 `ffmpeg.exe`，否则查找 `PATH`。测试还会直接调用 `ffprobe`。可用 `Get-Command ffmpeg, ffprobe` 检查环境。
- `cargo run` 启动调试版，`cargo build` 生成 `target\debug\qingluping.exe`，`cargo build --release` 生成 `target\release\qingluping.exe`。
- 程序按 Windows 登录会话限制单实例。启动后只唤起旧窗口时，先核实运行中的进程路径和版本。不要强制结束可能正在录制或合并文件的实例。若 EXE 被占用，可用 `cargo build --target-dir target\verify` 独立验证编译，说明实际生成的路径。
- 使用 UTF-8 读写源码和 Markdown。Windows PowerShell 读取中文文件时可显式指定 `Get-Content -Encoding utf8`。

## 代码地图

| 文件 | 主要职责 |
| --- | --- |
| [src/main.rs](src/main.rs) | 内联 Slint 主面板、窗口选择器和设置界面，动作分派、目标列表、设备选择、录制任务和事件轮询。 |
| [src/desktop.rs](src/desktop.rs) | 单实例、鼠标框选、窗口状态检查与还原。 |
| [src/explorer.rs](src/explorer.rs) | 查找并唤起已打开保存目录的资源管理器窗口。 |
| [src/region_menu.rs](src/region_menu.rs) | 显示器、应用窗口入口、上次选区和预设尺寸。 |
| [src/selector.rs](src/selector.rs) | 窗口列表模型、DWM 实时缩略图、滚动裁剪和目标选择。 |
| [src/outline.rs](src/outline.rs) | 选区边框、移动缩放、录制状态和捕获排除。 |
| [src/sound_menu.rs](src/sound_menu.rs) | Slint 声音弹窗、选项同步，以及录制区域菜单复用的原生菜单封装。 |
| [src/engine.rs](src/engine.rs) | 画面捕获、截图、暂停与停止、FFmpeg 子进程、编码器探测和录制事件。 |
| [src/audio.rs](src/audio.rs) | 系统回环和麦克风采集、PCM 缓存、重采样、混音、音频导出和视频合成。 |
| [src/keys.rs](src/keys.rs) / [src/preferences.rs](src/preferences.rs) | 快捷键解析和注册、按键录入、设置校验与应用。 |
| [src/config.rs](src/config.rs) | 默认值、JSON 配置读写、输出目录和共享文件编号。 |
| [build.rs](build.rs) / [assets](assets) | 从 `logo.svg` 生成多尺寸 ICO 并嵌入 EXE。Slint 窗口单独引用 `assets/logo.png`，更新标志时一并核对 PNG 和 ICO。 |

## 修改时要保留的行为

### 界面与交互

- 主面板保持紧凑，视频和音频模式左右切换。录制目标从「录制区域」进入，设备从「声音」选择，格式和采样率放在设置中。主面板无需常驻刷新按钮或快捷键提示条。
- 打开声音菜单时重新枚举设备，按设备身份保留选择，避免因列表顺序变化切到另一支麦克风。视频和音频分别保存本次运行的选择。切换选项只更新现有弹窗，避免销毁重建造成闪烁。点击外部或 Esc 关闭。
- Slint 窗口显示后，原生句柄可能要到后续事件循环才可用。回调优先捕获弱引用，避免窗口循环持有。耗时的捕获、编码和文件处理放在工作线程，通过现有消息通道更新 UI。
- 修改 Slint 的动作编号时，同时检查 `on_action`、快捷键映射、选择器回调和测试。设置中的快捷键通过直接按键录入，编辑时不要触发实际录制。

### 录制目标与边框

- 区分 `desktop::listed`、`available` 和 `restore_target`。枚举和定时检查只读取状态，允许最小化的应用出现在列表中。仅在用户选择、开始录制或截图时尝试还原。不要为生成预览而启动后台录制。
- 目标索引 0 表示全屏。有选区时索引 1 表示选区，应用窗口索引从 2 开始，否则从 1 开始。修改列表时检查选中目标与实际窗口句柄是否仍然对应。目标失效时提示重新选择，禁止静默回退到全屏。
- DWM 缩略图覆盖在 Slint 表面上。调整选择器行高、预览位置、滚动区域或缩放时，同步检查 `Thumbnail::place` 的坐标、裁剪和 DPI 换算。窗口关闭或行滚出视口后释放缩略图。
- 框选结束后恢复主面板。最小化主面板、切换到纯音频或改用其他目标时隐藏边框。录制中锁定选区。保留捕获排除及失败时隐藏边框的逻辑，录像和截图都要验证。

### 编码、配置与文件

- 纯音频路径不启动屏幕捕获。暂停时保持音画时间一致，停止后等编码、混音及封装结束再报告保存成功。视频合成失败时保留已有的无声视频。
- 自动编码仍需按实际输出尺寸探测 GPU，并保留 CPU 回退。修改 FFmpeg 参数时检查软件编码路径、中文及带空格的路径、子进程退出状态和错误提示。
- `Config` 使用 `serde(default)` 兼容旧配置。新增字段要补默认值和旧配置加载测试。格式、采样率、码率和编码器使用索引存储，修改选项顺序前检查已有配置的含义。
- 录像、独立录音和截图统一通过 `Store::allocate` 分配编号，跳过已有文件。测试使用临时目录或 `Store::test`，不要覆盖用户设置或真实录制文件。
- `target/`、日志和本机录制产物不作为源码提交。用户可见的操作、默认值或依赖发生变化时，同步更新 README。

## 验证

文档改动检查相对链接、命令、界面名称和默认值。Rust 改动按影响范围执行以下检查。

```powershell
cargo fmt --check
cargo check
cargo test
cargo build
```

若只检查一个场景，可分别运行下列命令。带 `--ignored` 的测试需要真实 Windows 桌面或设备，按任务选用。

```powershell
cargo test config::
cargo test audio::tests::two_tones
cargo test inspect_targets -- --ignored --nocapture
cargo test record_own_panel -- --ignored --test-threads=1 --nocapture
cargo test outline::capture_excludes_outline -- --ignored --test-threads=1 --nocapture
```

完整回归会操作桌面、临时注册快捷键、打开音频设备并探测 GPU。选择不干扰用户当前录制的时机，串行执行。

```powershell
cargo test -- --include-ignored --test-threads=1 --nocapture
```

- `inspect_targets` 只输出指定应用的窗口数量和最小化数量。应用未运行时数量可能为零，测试通过本身不能证明目标已列出。
- `record_own_panel` 使用程序自己的窗口。检查 `target\smoke` 最新截图和录像，声音弹窗快照位于 `target\sound.ppm`。不要用用户的私人页面或真实会议内容做测试素材。
- 变更窗口选择器时，手动检查最小化、还原、滚动、长标题和关闭目标。变更声音弹窗时，检查连续切换、焦点移出、Esc 和两种模式的设备选择是否独立。
- 交付时区分已执行的验证、未覆盖的硬件或交互场景，以及生成的可执行文件路径。不要把编译通过当作实机录制验证。
