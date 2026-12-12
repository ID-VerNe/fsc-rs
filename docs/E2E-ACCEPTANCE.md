# fsc-rs release E2E 验收手册

本文是 release 后必跑的标准验收流程。脚本不依赖 Rust 进程内 API，也不读测试专用状态；所有结论来自真实 `target\release\fsc-rs.exe` 的窗口、前台状态、落盘文件和剪贴板。

## 1. 环境前提

- Windows 10/11，当前用户可创建窗口、写 `%TEMP%`、访问剪贴板。
- 关闭原版 **FastStone Capture**（`FSCapture.exe`）。它的红色截图 overlay 会污染截图和前台判断。
- 显示器缩放可以是 150%；脚本启动时调用 `SetProcessDpiAwarenessContext(-4)`，坐标按物理像素处理。
- 使用 **Windows PowerShell 5.1** 运行（脚本含中文，必须保持 UTF-8 BOM）。
- 不需要 PIP/虚拟桌面；脚本用 Win32 `SetCursorPos`、`mouse_event`、`keybd_event` 和 `CopyFromScreen` 操作本机桌面。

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

# 7) 默认保存路径/另存为入口（当前基线为 FAIL，见第 6 节）
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\e2e-acceptance.ps1 -Scenario Save -DefaultSavePath
```

可选参数：

| 参数 | 说明 |
| --- | --- |
| `-Exe` | 被测 exe 路径，默认 `target\release\fsc-rs.exe` |
| `-OutRoot` | 报告根目录，默认 `tests\out\acceptance` |
| `-IdleMinutes N` | `Idle` 场景闲置分钟数；`0` 表示 SKIP |
| `-KeepRunning` | 结束后不杀进程，便于人工接管；默认会 `Stop-App` |
| `-DefaultSavePath` | `Save` 场景不注入 `FSC_RS_OUT`，走产品默认入口 |

## 3. 场景矩阵

| 场景 | 做什么 | 关键断言 |
| --- | --- | --- |
| `Plan` | 打印场景清单 | 不启动 exe；退出码 0 |
| `WindowFlow` | 启动 → 全屏截图 → D | 预览可见/前台；Draw 前台；预览隐藏 |
| `Save` | 画矩形 → Ctrl+S | 进程存活；文件创建且 >1 KB；预览恢复/前台；Draw 隐藏 |
| `Save -DefaultSavePath` | 不注入环境变量 → Ctrl+S | 进程存活；默认路径/另存为对话框符合预期 |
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

被测：`target\release\fsc-rs.exe`，9,891,328 B，SHA256 `24739D36084E17792B15A99FEBB367C05F25765B7E759147BCD7A65489D03876`。

| 场景 | 结果 | 归因 |
| --- | --- | --- |
| `WindowFlow` | PASS | 捕获/预览/Draw 置顶链路正常 |
| `Save` | PASS | 显式 `FSC_RS_OUT` 下落盘 2,761,408 B；Draw 关闭；预览恢复 |
| `Save -DefaultSavePath` | FAIL | Ctrl+S 后 <500 ms 进程退出，无对话框、无文件；见 #78 / #48 |
| `EscapeClose` | FAIL | Esc 关闭预览后进程退出；见 #78 |
| `RoundTrip` | FAIL | 第一轮 PASS；第二轮开始前 Esc 关闭旧预览即退出；见 #78 |
| `Copy` | FAIL | Ctrl+C 后进程退出；见 #78 / #52 |
| `CopyNoSelection` | FAIL | Ctrl+C 后进程退出；见 #78 / #52 |

结论：当前 release **不满足发版门槛**。`WindowFlow` 和显式路径 `Save` 可稳定通过，说明 E2E 取证链路本身有效；失败集中在关闭路径与默认保存入口，不是脚本误报。

## 7. Release gate

发版前至少满足：

- `WindowFlow`、`Save`（显式路径）、`EscapeClose`、`RoundTrip`、`Copy`、`CopyNoSelection` 全部 PASS。
- `Save -DefaultSavePath` 按产品定义 PASS：要么出现另存为对话框并可取消后保留 Draw，要么按明确默认路径落盘；不能静默退出。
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
- #77：Console 子系统窗口彻底隐藏或改 Windows 子系统后，移除脚本里的 `FindConsole` 兜底。
