# 热键诊断探针 `--hotkey-probe`（issue #30）

把「组合键是否被后台进程占用」与「`WM_HOTKEY` 派发链路是否通」两件可自动判定的事，做成短生命周期、headless 的诊断进程。物理键盘按键与真实滚动目标拼接仍属人工复检，见文末清单。

## 运行

```powershell
# 构建（独立 target 目录，规避增量/包装器干扰）
$env:CARGO_TARGET_DIR="C:\Users\VerNe\Desktop\fsc-rs\.worktrees\target-30"
$env:CARGO_INCREMENTAL='0'
cargo build --release

# 跑探针；子命令可选 occupancy | dispatch | all，默认 all
.\$env:CARGO_TARGET_DIR\release\fsc-rs.exe --hotkey-probe all
```

- `FSC_RS_PROBE_OPEN=0`（或加 `--no-open-overlay`）关闭 overlay 打开检查，只跑路由层判定。
- 探针**不注册应用真实热键**：占位段每个组合注册到自己的 message-only 窗口后立即注销；派发段不调用 `RegisterHotKey`，slot 表为本地只读副本。
- 退出码：`0` 全部空闲且路由通；`1` 至少一个组合被占用；`2` 内部 / 路由错误。

## 输出怎么读

结论行均为机器可判读格式：

- 占位：`slot=2 combo=Alt+Shift+A mods=0x05 vk=0x41 state=free`
  - `state=free`：此刻该组合可被新注册（空闲），注册后已立即注销。
  - `state=occupied`：`ERROR_HOTKEY_ALREADY_REGISTERED`(1409)，已有其它注册方占用。
  - `state=error code=N`：其它 OS 错误，原样输出 `GetLastError()`。
- 派发：`dispatch slot=2 mode=2 handler=hit overlay=present class=FSCaptureWindowOverlay`
  - `handler=miss`：`WM_HOTKEY` 未到达处理函数（投递 / 路由层问题）。
  - `handler=hit overlay=present`：处理函数已调用，对应 overlay 类名在超时窗口内枚举到。
  - `handler=hit overlay=absent class=...`：处理函数已调用，但 overlay 没出来（与「没被调用」分开记录，不合并成一个失败）。
  - `overlay=not-checked opt-in`：未开 overlay 检查（环境变量关闭）。
  - `overlay=not-mapped`：该 mode 没有可枚举的目标 overlay 类名（放大镜 / 全屏等）。
- 汇总行：`probe result: free=N occupied=N error=N dispatch=ok|partial`

## 限制：Windows 不告知占用进程是谁

`RegisterHotKey` 失败只回错误码，**不回传占用者进程名 / 窗口**。本探针只给组合 + 错误码，不输出「某进程占用」这类结论；也不做冲突时自动换键。

两点读数注意：

- 若已有 `fsc-rs` 实例在运行，它自己持有的组合也会读成 `occupied`；测「干净会话占用」前先退出所有 `fsc-rs` 实例。
- 1409 只说明「被占用」，占用方可能是其它应用，也可能是本进程的残留注册；探针无法进一步区分。

## 本次实测结论（2026-12-11，n=5 轮一致，release；变基到 master `56521e5` 前后多轮，commit 见对应 PR）

- 占位：5/5 slot `free`，0 occupied，0 error；探针进程退出后无残留热键 / 窗口（枚举仅见 PowerToys FancyZones 的不可见 overlay，与本程序无关）。
- 派发（向探针窗口直投 `WM_HOTKEY`）：slot 2 / 3 / 6 `handler=hit`，对应 overlay 类名 `FSCaptureWindowOverlay` / `FSCaptureRectOverlay` / `FSCaptureScrollOverlay` 均 `present`；slot 5 / 10 无 handler，跳过。
- 叠加层由看门狗 `WM_CLOSE` 关闭，日志 `capture cancelled` 为预期行为（无人点击）；本轮**未产出拼接 PNG**。
- 边界：直投 `WM_HOTKEY` 只验证「消息到达本进程后的路由与 overlay 创建」，**不等于**物理键盘投递已验证（见下节）。

## 未验证（需物理键盘 / 干净会话）人工清单

> 以下各项探针无法自证，回签前一律标注「未验证（需物理键盘）」，不得写「已验证通过」。

### A. 物理键盘两条热键是否弹出

1. 退出所有 `fsc-rs` 实例；干净会话启动 release 二进制，`FSC_RS_TRACE=1`，记录 stderr slot 表。
2. 物理按 `Alt+Shift+A`：
   - 观察点：窗口 / 对象选择层是否可见；类名 `FSCaptureWindowOverlay`、标题 `FSCaptureWindow`；stderr 是否出现 `[trace] WM_HOTKEY id=2`。
   - 期望：overlay 可见，到达打点出现。
3. 物理按 `Ctrl+Alt+Shift+A`：
   - 观察点：滚动选择层；类名 `FSCaptureScrollOverlay`、标题 `FSCaptureScroll`；打点 `WM_HOTKEY id=6`。
4. 失败时收集：stderr 全文、slot 表、overlay 类名枚举（`tests/winlist.ps1` 或 e2e 脚本的 `FindByClass`）、屏幕截图；记录前台窗口与会话内运行的后台进程。

### B. 真实滚动目标一次自动下滚拼接

1. 打开可滚动目标（记事本 / 浏览器长页）。
2. `Ctrl+Alt+Shift+A` 出滚动层后点击目标，等待自动下滚拼接。
   - 观察点：是否产出拼接 PNG（`[capture] accepted WxH`；如需自动保存调试 PNG，需显式开启 `FSC_RS_DEBUG_DUMP=1`，默认关闭）；拼接是否完整、有无漏段。
3. 失败时收集：stderr（`capture cancelled` 或失败原因通道文本）、目标窗口类名 / 尺寸、截图、拼接 PNG（如有）。

### 不在本探针范围

- 后台占用进程逐一排查（探针只给占用信号，不给占用者名）。
- 主面板按钮入口与快捷键行为一致性的真机比对。
- 冲突 / 失败可见提示在真实按键下的表现。

## 清理条件

本旗标为诊断用途：#30 回签关闭、物理键盘与拼接复检完成后移除；最迟 `2027-03-11` 由周度巡检清理（PIPE-FLAG-008）。
