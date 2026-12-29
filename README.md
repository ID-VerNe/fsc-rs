# fsc-rs

用 Rust 重写的 Windows 原生截屏与标注工具（FastStone Capture 兼容实现），采用 **Win32 原生外壳 / 捕获层 + egui/eframe 编辑页** 的混合架构，兼顾低延迟捕获、完整标注能力、高 DPI 适配与无障碍体验。

## 核心特性

- **捕获模式（`src/capture/`）**：
  - 矩形区域截图（`Alt+A`，支持冻结桌面并行抓帧、XOR 十字线、5× 放大镜与实时坐标/像素色值读数栏、角落提示、拖选后 8 手柄二次微调及 `Ctrl+C` / `Ctrl+S` / `Ctrl+P` 快捷直出）
  - 窗口 / 对象截图（`Alt+Shift+A`，支持 DWM 扩展边框、`Ctrl+Click` 多选，以及 `Tab`/`Shift+Tab`、`PageUp`/`PageDown` 与受 `SingleKeyShortcutMode` 控制的 `[`/`]`/`M` 键盘操作）
  - 滚动窗口长截图（`Ctrl+Alt+Shift+A`，`scroll_engine` 自动下滚与重叠带拼接，支持 `C` 切换自定义区域模式）
  - 活动窗口、全屏、自由手绘、固定区域、重复上次捕获
  - 屏幕辅助工具：屏幕放大镜（`magnifier`）、取色器（`color_picker`）、屏幕十字线（`crosshair`）、屏幕标尺（`ruler`）、屏幕聚焦（`focus`）
  - 捕获叠层统一采用事件驱动的前台等待（`overlay_win32.rs`），无忙等轮询
- **置顶贴图窗口（`src/pin/`）**：
  - 无边框原生 Win32 置顶贴图（`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED`），可通过矩形捕获 `Ctrl+P`、预览工具栏/菜单或「钉在屏幕」输出目标创建
  - 支持鼠标拖动、滚轮比例缩放（10%–800%）、`Ctrl+0` 还原 1:1、数字键 `1`–`9`/`0` 与右键菜单调节透明度（10%–100%）、复制/保存/在预览中打开，以及 `Esc` 或双击关闭
- **预览窗口（`src/preview/`）**：
  - 原生 Win32 宿主，17 按钮两行工具栏（含「钉在屏幕」）、多标签页、6 种选区模式与 8 手柄、缩放（适应 / 1:1 / 适应宽度 / 步进）、`CF_DIB` 剪贴板复制/剪切/粘贴
  - 统一 DPI 缩放 chrome、非阻塞后台保存管线（`src/save_worker.rs`，支持 PNG / JPEG / BMP / GIF / TIFF 原子落盘与异步完成回写）以及未保存标签关闭/退出守护
  - 统一单键快捷键模式（`SingleKeyShortcutMode`：`Enabled` / `RequireAlt` / `Disabled`），同时作用于预览窗口、Draw 编辑器与捕获叠层
- **Draw 标注编辑器（`src/editor/`）**：
  - 单例 `eframe`/`egui` 窗口进程启动时仅建一次并按需唤醒（`request_repaint`），避免反复重建窗口树的卡顿
  - 23 种工具（选择、画布选区、文本/文本框、步骤编号、箭头/折线/花式线、矩形/椭圆/多边形、荧光笔、填充、模糊、橡皮、括号、放大镜）、Emoji / 鼠标指针插入、19 色调色板 + RGB/Hex/系统取色、阴影设置、扩展画布、撤销/重做
  - CPU 光栅化 + ROI 合成（含 4K 平滑模糊优化），保证画布所见即最终 flatten 输出；支持 `SingleKeyShortcutMode` 工具快捷键策略与画布键盘对象切换/层级/上下文菜单快捷键，详见 [docs/KEYMAP.md](docs/KEYMAP.md)
- **浮动主面板、托盘与设置（`src/main_panel.rs`、`src/shell/`、`src/settings_dialog/`）**：
  - 兼容 FastStone 的 `fsc.db`（Delphi `TPF0` 二进制格式）配置读写与原子替换（`MoveFileExW`）
  - 原生 Win32 模态设置对话框（捕获 / 输出含「钉在屏幕」 / 常规 / 15 组全局热键即时提交、重复热键校验与系统注册冲突实时状态）
  - `zh-CN` / `en-US` 双语界面（`src/i18n/`），DPI 缩放 GDI 矢量图标与图标档位（`Small` / `Medium` / `Large` / `XL`）实时生效
- **高 DPI 与无障碍（`src/dpi.rs`、`src/theme.rs`、`src/a11y.rs`、`src/ui_focus.rs`）**：
  - Per-Monitor V2 DPI 感知与自适应文字/控件缩放
  - WCAG 2.2 AA 主题色板与 Windows 高对比度同步
  - Win32 UI Automation（UIA）提供程序（支持 `HasKeyboardFocus`、`SetFocus`、实时播报器与销毁阶段无竞态断连）、`egui` AccessKit 集成及完整键盘焦点导航
- **自动发布与签名自动更新（`src/updater/`、`src/update_dialog/`）**：
  - 基于 Ed25519 签名清单（`update.json` / `SHA256SUMS.sig`）与 WinHTTP 下载校验
  - 非模态 Win32 更新状态对话框（不阻塞全局热键与托盘捕获），支持实时下载进度、发行说明、错误重试、托盘气泡直达以及安装重启前的预览未保存编辑拦截，详情见 [docs/AUTO-UPDATE.md](docs/AUTO-UPDATE.md)

## 模块结构

```text
src/
├── main.rs                 # 入口、CLI 参数、崩溃日志钩子、Per-Monitor V2 DPI 初始化
├── dpi.rs                  # Per-Monitor V2 DPI 感知与缩放工具
├── theme.rs                # WCAG 2.2 AA 色板与 Windows 高对比度同步
├── a11y.rs                 # Win32 UIA 提供程序与实时区域播报
├── ui_focus.rs             # Win32 键盘焦点状态机与高对比度焦点环
├── win32_gdi.rs            # GDI RAII 封装（DIB、DPI 字体、XOR 画笔）
├── win32_tooltip.rs        # Win32 Tooltip 控件封装
├── winvis.rs               # 捕获 → 预览 → Draw 窗口可见性纯状态机
├── image.rs                # 共享 RGBA 像素缓冲、多格式编解码与原子保存
├── save_worker.rs          # 有界单线程 FIFO 后台保存服务
├── main_panel.rs           # 浮动主面板（TMainPanel）
├── probe.rs                # --hotkey-probe 诊断探针
├── config/
│   ├── mod.rs              # fsc.db 读写与跨平台原子文件替换（MoveFileExW）
│   ├── state.rs            # 本地用户数据目录（%LOCALAPPDATA%\fsc-rs）与状态迁移
│   ├── tpf0.rs             # Delphi TPF0 二进制编解码
│   └── settings/           # ProgramSettings（mod.rs / codec.rs / tests.rs）
├── i18n/                   # 双语字符串表（mod.rs / en.rs / zh.rs / tests.rs）
├── settings_dialog/        # Win32 模态设置窗（mod.rs / model.rs / controls.rs / tabs.rs / tests.rs）
├── shell/                  # 主壳：热键、托盘、菜单、倒计时、分发与输出路由
│                           # （mod.rs / hotkeys.rs / tray.rs / menu.rs / countdown.rs / dispatch.rs / output.rs / tests.rs）
├── capture/                # 桌面冻结与各捕获/工具叠层（freeze / overlay / overlay_win32 / window_overlay /
│                           # scroll / scroll_engine / magnifier / color_picker / crosshair / ruler / focus /
│                           # freehand / fixed_region / dib_copy / hit / tips / a11y）
├── pin/                    # 无边框 Win32 置顶贴图窗口（mod.rs）
├── preview/                # Win32 预览窗（mod.rs / ops.rs / render.rs / selection.rs / toolbar.rs / tests.rs）
├── editor/                 # Draw 编辑器（mod.rs / model.rs / raster.rs / clipboard.rs / filedialog.rs / host.rs /
│                           # board/{mod,paint,pixel_ops,selection,tool,tests}.rs /
│                           # host_ui/{mod,icons,pages,rail,tests}.rs）
├── update_dialog/          # 非模态 Win32 自动更新状态对话框（mod.rs / model.rs）
└── updater/                # 签名更新清单校验、WinHTTP 下载与调度（mod.rs / types.rs / feed.rs /
                            # http.rs / download.rs / state.rs / service.rs / test_support.rs）
```

## 命令行参数

| 参数 | 说明 |
| --- | --- |
| `[path/to/fsc.db]` | 可选，显式指定配置文件路径（以 `.db` 结尾）；默认使用 `%LOCALAPPDATA%\fsc-rs\fsc.db` |
| `--version` | 打印当前构建版本号并退出 |
| `--check-update` | 检查远端签名更新清单（不下载），打印结果并以 0/2 退出 |
| `--verify` | 验证指定 `fsc.db` 的 TPF0 往返编解码一致性 |
| `--probe` | 打印 DPI 感知级别、虚拟桌面尺寸与显示器布局 |
| `--hotkey-probe [occupancy\|dispatch\|all] [--no-open-overlay]` | 运行无头热键占用与派发诊断探针，详见 [docs/HOTKEY-PROBE.md](docs/HOTKEY-PROBE.md) |
| `--capture-test [out.png]` | 无头桌面冻结 + 裁剪 + PNG 落盘自检 |
| `--window-test <x> <y> [out.png] [hwnd]` | 无头窗口捕获自检 |
| `--pixel-consistency` | 连续两次冻结桌面并比对静态像素一致性 |
| `--preview-test [ms]` / `--preview-demo [ms]` | 使用合成渐变图打开预览窗并定时关闭，用于冒烟/截图验证 |

## 环境变量

完整说明见 [docs/FLAGS.md](docs/FLAGS.md)：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `FSC_RS_DEBUG_DUMP` | 关闭（未设置） | 设为 `1` / `true` / `yes` / `on`（不区分大小写）时，捕获完成后额外写出调试 PNG |
| `FSC_RS_OUT` | 未设置 | 自动化/E2E 显式输出路径覆盖（编辑器保存直存；启用 `FSC_RS_DEBUG_DUMP` 时作为调试 PNG 路径） |
| `FSC_RS_TRACE` | 关闭 | 开启各模块（shell / preview / overlay / Draw）的 stderr 调试追踪输出 |
| `FSC_RS_PROBE_OPEN` | `1`（开启） | 设为 `0` 可在 `--hotkey-probe` 中跳过 overlay 打开检查 |
| `FSC_RS_FREEZE_DIAG` | 关闭 | 输出桌面冻结抓帧的详细诊断信息 |
| `FSC_RS_RELEASE_VERSION` | 编译期可选 | 发布构建注入 `<yyyy>.<MMdd>.<HHmmss>` 版本号（缺失时回退 `Cargo.toml` 版本） |

## 构建、测试与 CI 门禁

本仓库面向 Windows 平台（`x86_64-pc-windows-msvc`），`Cargo.toml` 使用 Rust 2021 edition：

```powershell
# 代码格式检查
cargo fmt --all -- --check

# Clippy 静态检查（与 CI 门禁一致，任意告警直接失败）
cargo clippy --all-targets -- -D warnings

# 运行全部单元测试
cargo test --all-targets

# Release 构建与 Windows GUI 子系统校验（Subsystem=2，无控制台窗口）
cargo build --release
pwsh -NoProfile -File scripts/check-release-subsystem.ps1

# 资产与隐私门禁
pwsh -NoProfile -File scripts/check-assets.ps1 -All

# 测试计数一致性守护（与 CI test-case-list 比对）
pwsh -NoProfile -File scripts/test-parity.ps1
```

在非 Windows 环境仅做编译/静态检查时，可添加 Windows MSVC 目标进行交叉检查：

```bash
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc --all-targets
cargo clippy --target x86_64-pc-windows-msvc --all-targets -- -D warnings
```

CI 工作流定义在 [`.github/workflows/ci.yml`](.github/workflows/ci.yml)（`rustfmt` → `clippy --all-targets -- -D warnings` → `test` → `test-parity` → `check-assets` → `release subsystem`），自动发布工作流定义在 [`.github/workflows/release.yml`](.github/workflows/release.yml)（含 `--locked` 锁定检查与测试、固定版本 `innosetup` 与哈希校验的签名依赖）。

## 文档导航

- [docs/KEYMAP.md](docs/KEYMAP.md) — Draw 编辑器键位与快捷键表
- [docs/FLAGS.md](docs/FLAGS.md) — 特性开关登记表与环境变量说明
- [docs/AUTO-UPDATE.md](docs/AUTO-UPDATE.md) — 自动发布工作流与签名自动更新机制
- [docs/HOTKEY-PROBE.md](docs/HOTKEY-PROBE.md) — `--hotkey-probe` 热键诊断探针说明
- [docs/E2E-ACCEPTANCE.md](docs/E2E-ACCEPTANCE.md) — Release E2E 验收手册
- [docs/UI-UX-ALIGNMENT.md](docs/UI-UX-ALIGNMENT.md) — UI/UX 对齐报告与布局说明
- [docs/PRECOMMIT-HOOKS.md](docs/PRECOMMIT-HOOKS.md) — 本地 `pre-commit` 资产/隐私门钩子
- [docs/ci/test-count-parity.md](docs/ci/test-count-parity.md) — 本机与 CI 测试计数一致性诊断与门禁说明
- [AGENTS.md](AGENTS.md) — 仓库管线契约与协作约定
