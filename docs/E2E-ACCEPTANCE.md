# fsc-rs release E2E 验收手册

本文是 release 后必跑的标准验收流程。脚本不依赖 Rust 进程内 API，也不读测试专用状态；所有结论来自真实 `target\release\fsc-rs.exe` 的窗口、前台状态、落盘文件和剪贴板。

## 1. 环境前提

- Windows 10/11，当前用户可创建窗口、写 `%TEMP%`、访问剪贴板。
- 关闭原版 **FastStone Capture**（`FSCapture.exe`）。它的红色截图 overlay 会污染截图和前台判断。
- 显示器缩放可以是 150%；脚本启动时调用 `SetProcessDpiAwarenessContext(-4)`，坐标按物理像素处理。
- 使用 **Windows PowerShell 5.1** 运行（脚本含中文，必须保持 UTF-8 BOM）。
- 不需要 PIP/虚拟桌面；截图用 `CopyFromScreen`。Copy 场景的选区拖拽走 `PostMessage` 鼠标消息直送预览 hwnd（客户区坐标）；Ctrl+C 在 `AttachThreadInput` + `SetForegroundWindow` + 轮询确认前台后用 `keybd_event` 发送。`SetCursorPos`/`mouse_event` 物理光标仅保留给 Save/RoundTrip 的 Draw 图标点击场景。

## 2. 快速开始

在仓库根目录执行：

```powershell
# 1) 只列场景，不启动 exe
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Plan

# 2) release 冒烟：窗口链路
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario WindowFlow

# 3) 保存主路径（脚本注入 FSC_RS_OUT，确定性最高）
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Save

# 4) 关闭路径：Esc 回面板
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario EscapeClose

# 5) 同进程连续两轮
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario RoundTrip

# 6) 复制路径
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Copy
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario CopyNoSelection

# 7) 默认保存入口：另存为对话框 → Esc 取消 → Draw 保留 / 进程存活 / 无新文件
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Save -DefaultSavePath

# 8) 对话框确认落盘分支（注入不稳记 SKIP，不伪造 PASS）
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Save -DefaultSavePath -ConfirmSavePath
```

可选参数：

| 参数 | 说明 |
| --- | --- |
| `-Exe` | 被测 exe 路径，默认 `target\release\fsc-rs.exe` |
| `-OutRoot` | 报告根目录，默认 `tests\out\acceptance` |
| `-IdleMinutes N` | `Idle` 场景闲置分钟数；`0` 表示 SKIP |
| `-KeepRunning` | 结束后不杀进程，便于人工接管；默认会 `Stop-App` |
| `-DefaultSavePath` | `Save` 场景不注入 `FSC_RS_OUT`，走产品默认另存为入口（对话框 → Esc 取消 → Draw 保留） |
| `-ConfirmSavePath` | 仅与 `-DefaultSavePath` 配合：跑「对话框确认落盘」分支；注入不稳记 SKIP |

## 3. 场景矩阵

| 场景 | 做什么 | 关键断言 |
| --- | --- | --- |
| `Plan` | 打印场景清单 | 不启动 exe；退出码 0 |
| `WindowFlow` | 启动 → 全屏截图 → D | 预览可见/前台；Draw 前台；预览隐藏 |
| `Save` | 画矩形 → Ctrl+S（显式 `FSC_RS_OUT`） | 进程存活；文件创建且 >1 KB；预览恢复/前台；Draw 隐藏 |
| `Save -DefaultSavePath` | 不注入环境变量 → Ctrl+S | 另存为对话框可见；Esc 取消后 Draw 保留、进程存活、无新落盘文件；确认落盘分支注入不稳记 SKIP |
| `RoundTrip` | 同进程两轮截图 → D → Ctrl+S | 每轮都满足 Save 的 5 项，且第二轮仍能截图 |
| `EscapeClose` | 预览按 Esc | 预览关闭；主面板恢复；进程存活 |
| `Copy` | 预览拖选区 → Ctrl+C | 预览关闭；剪贴板含位图；进程存活 |
| `CopyNoSelection` | 不选区 → Ctrl+C | 预览保留；进程存活 |
| `Idle` | 预览闲置 N 分钟 | 进程存活；预览仍在 |

## 4. 报告与取证

每次运行在 `tests\out\acceptance\<yyyyMMdd-HHmmss>\` 下生成：

- `RESULT.md`：人读摘要，逐条 `PASS` / `FAIL` / `SKIP`。
- `result.json`：机读结果，含 `id`、`status`、`detail`、`evidence`。
- `01-preview.png`、`02-draw.png`、`03-after-save.png` 等：窗口截图。
- `proc-*.out.log`、`proc-*.err.log`：被测进程 stdout/stderr；进程退出时优先看这里。

退出码：有任一 `FAIL` 返回 1；否则 0。报告目录在 `finally` 前写入；即使场景异常也会留下 `harness.exception`。

## 5. 脚本实现约定

- 主面板命令：`WM_USER_FSC_PANEL = 0x8002`，`CMD_FULL_SCREEN = 5`；通过 `PostMessage` 触发，不依赖图标坐标。
- 窗口识别：主面板 `FSCaptureMainPanel`，预览 `FscRsPreview`，Draw `Window Class` + 标题 `绘制`。
- 按键：Ctrl+S `0x53`、Ctrl+C `0x43`、F9 `0x78`、D `0x44`、Esc `0x1B`。发送前 `SetForegroundWindow`，避免焦点假阴性。
- 连续截图：`Open-FullScreenPreview` 发现旧预览时先发 Esc 关闭，等面板线程退出 preview loop；否则新的 `WM_USER_FSC_PANEL` 不会被处理。
- 保存隔离：默认把 `FSC_RS_OUT` 指到本次 `runDir\saved.png`，避免污染用户文件；`-DefaultSavePath` 才走真实默认入口。
- 编辑脚本后必须重加 BOM：

```powershell
$p = 'tests\e2e-acceptance.ps1'
$t = [IO.File]::ReadAllText($p, [Text.Encoding]::UTF8)
[IO.File]::WriteAllText($p, $t, (New-Object Text.UTF8Encoding($true)))
```

## 6. 当前基线（2026-12-12）

被测：`target\release\fsc-rs.exe`，9,894,400 B，PE 头 `Subsystem=2 (Windows GUI)`（#77，旧 master 构建为 `Subsystem=3 (Console)`）；本机构建 SHA256 见对应轮次 `RESULT.md`。

| 场景 | 结果 | 归因 |
| --- | --- | --- |
| `WindowFlow` | PASS | 4/4：捕获/预览/Draw 置顶链路正常；`release.no-console` 无控制台宿主窗口 |
| `Save` | PASS | 6/6：显式 `FSC_RS_OUT` 下落盘 2,794,778 B；Draw 关闭；预览恢复/前台；无控制台窗口 |
| `Save -DefaultSavePath` | PASS | 5/5：另存为对话框可见；Esc 取消后 Draw 保留、进程存活、无新落盘文件；确认落盘分支注入不稳记 SKIP（`save.dialog-confirm`） |
| `Copy` | PASS | #83：选区拖拽走直接窗口消息（`WM_LBUTTONDOWN`/`WM_MOUSEMOVE`/`WM_LBUTTONUP`，客户区坐标）；落点按客户区比例计算，预留顶部工具栏 98px、底部标签+状态栏 42px，纵向取中线 ±10%。Ctrl+C 前 `AttachThreadInput` → `SetForegroundWindow` → 轮询确认 `GetForegroundWindow()==preview`，拿不到记 `copy.foreground-failed` 并重试整轮；`copy.preview-closed`、`copy.clipboard-image` PASS |
| `CopyNoSelection` | PASS | 无选区 Ctrl+C 不关预览、不退进程（`copy.noselection.preview-visible` PASS） |
| `EscapeClose` / `RoundTrip` | PASS | Esc 回面板（预览隐藏、主面板恢复）；两轮截图→D→Ctrl+S 闭环，无回归 |

结论：本单改动面内的 Copy 选区注入链路通过；无选区、Esc 与连续两轮路径无回归。release 不再附带控制台窗口；其余关闭路径的回签状态以 #78 台账为准。

## 7. Release gate

发版前至少满足：

- **PE 子系统断言**：`scripts/check-release-subsystem.ps1` 读取 release exe 的 `e_lfanew` + `OptionalHeader.Subsystem`，要求 `Subsystem=2 (Windows GUI)`；门禁失败即 FAIL，不允许静默跳过。debug 构建保留 Console 子系统便于开发，不在本门禁覆盖范围。
- **无控制台窗口**：启动后枚举本进程可见窗口，不得出现 `CASCADIA_HOSTING_WINDOW_CLASS` 等控制台宿主窗口；主面板 `FSCaptureMainPanel` 可见（`release.no-console`）。
- `WindowFlow`、`Save`（显式路径）、`EscapeClose`、`RoundTrip`、`Copy`、`CopyNoSelection` 全部 PASS。
- `Save -DefaultSavePath` 按产品定义 PASS：另存为对话框出现，Esc 取消后保留 Draw、进程存活、无新落盘文件；确认落盘分支注入不稳可记 SKIP，但不得静默退出或静默写临时目录。
- `RESULT.md` 里每个 FAIL 都能映射到具体 issue 和截图/日志；不得用“手工看起来正常”覆盖脚本 FAIL。
- 任何 `harness.exception` 视为失败，先修脚本或环境，不能当作产品 PASS。

## 8. 排障

- **进程退出但无 WER**：先看 `proc-*.out.log` / `proc-*.err.log`；当前 #78 是静默退出，Windows Application 日志可能没有记录。
- **截图被红色框污染**：原版 `FSCapture.exe` 还在运行；关掉再跑。
- **预览一直不出现**：确认没有旧预览；脚本会自动 Esc。仍失败时看 `Open-FullScreenPreview` 的异常信息（含 `processAlive` / `exitCode` / `panelVisible`）。
- **中文乱码/语法错误**：脚本 BOM 丢了；按第 5 节重加 UTF-8 BOM。
- **多显示器 BitBlt 警告**：`[freeze] BitBlt failed ... retrying` 是副屏抓取重试，不影响主屏断言；但若截图尺寸异常，先简化到单屏复测。

## 9. 后续扩展

- #10：把矩形坐标偏移做成像素级断言，而不是只截图。
- #12：把 Select 重选的对象计数/手柄可见性做成断言。
- #53：把 10 分钟闲置闪退纳入定时或夜间任务。
- ~~#77：Console 子系统窗口彻底隐藏或改 Windows 子系统后，移除脚本里的 `FindConsole` 兜底。~~ 已闭合：release 改 Windows GUI 子系统，`FindConsole` 兜底已删除，PE 子系统断言进入 preflight。
