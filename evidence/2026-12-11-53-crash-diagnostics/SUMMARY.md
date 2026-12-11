# 预览窗口 abort 可诊断化 + 根因收敛取证（issue #53）

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 操作系统 | Windows 本机桌面 VERENEDES14，zh-CN，DPI 96 |
| 运行时 | PowerShell 7.6.4；cargo / Rust stable（toolchain `stable-x86_64-pc-windows-msvc`） |
| 构建目标目录 | `CARGO_TARGET_DIR=C:\Users\VerNe\Desktop\fsc-rs\.worktrees\target-53`（独立目录） |
| 工作树 / 分支 | `.worktrees/wt-53`，`fix/53-crash-diagnostics`，基线 `505d129`（origin/master） |
| 编译环境变量 | `RUSTC_WRAPPER=''`、`CARGO_INCREMENTAL=0`；未跑 `cargo fmt`（#38 全仓未 rustfmt 基线） |
| 取证会话 | agent `s_000ZhBuME2c`，subagent(parent=38459684665625346)，2026-12-11 |
| 冷启动声明 | 每次复测先确认无残留 `fsc-rs` 进程；Release 冷启动；`--preview-demo` 真实窗口 + 注入按键 |
| 样本次数 | 单测 1 轮（244 passed）；真机对照 2 轮（旧 / 新各 1 次，健康 demo 1 次）；改坏看红 2 条 |

## 2. 被测对象

- 旧二进制：`C:\Users\VerNe\Desktop\fsc-rs\target\release\fsc-rs.exe`，9,898,496 B，LastWriteTime `2026/12/11 17:17:43`，同目录无 `.pdb`（仅 `fsc-rs.exe` / `fsc-rs.d`）。
- 新构建：`target-53\release\fsc-rs.exe`，9,907,200 B；符号文件 `target-53\release\fsc_rs.pdb`，35,532,800 B（`[profile.release] debug = 1`，行号表调试信息）。
- 本次改动：全局 panic hook 落 `%LOCALAPPDATA%\fsc-rs\crash-<pid>.log`（时间 / pid / `file:line` / payload / `Backtrace::force_capture()`，保留 stderr）；wndproc 边界 `catch_unwind`（panic → 写日志 + `DestroyWindow` 确定性关闭，不静默继续绘制）；release 调试信息。
- 明确未改：`src/preview.rs:1293` 的 `usize` 8 字节拷进 4 字节切片根因（归 #52 / PR #56，另一单在修，本 PR 不重复改）。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行 `241 passed; 0 failed`。
2. 打补丁后：`cargo test --offline` 全量复跑；新增用例：
   - `panic_hook_tests::hook_writes_crash_log_with_location_payload_and_backtrace`：spawn 线程 panic，hook 写 `crash-<pid>.log`，断言含 payload / location / backtrace / `main.rs`。
   - `preview::tests::wnd_boundary_passes_body_result_through_when_healthy`：健康路径透传 body 返回值。
   - `preview::tests::wnd_boundary_catches_panic_and_returns_deterministic_failure`：边界内 panic 被捕获，返回 `0` 确定性失败。
3. 改坏看红（PIPE-CI-002）：
   - hook 用例：临时让 `write_crash_log` 打开文件前 `return None` → 用例 `NotFound` 失败（红）。
   - 边界用例：临时把 fallback 返回值 `0` 改为 `1` → 断言 `left=1 right=0` 失败（红）；健康用例仍通过。
   - 恢复后全量转绿（244 passed）。
4. Release 构建：`cargo build --release --offline`，确认 `fsc_rs.pdb` 落盘。
5. 真机对照（补充路径）：子代理无桌面接管权限，`omni_device_use` 不可用，退回 `--preview-demo`（真实 Win32 窗口 + `keybd_event` 注入 `Ctrl+C`）：
   - 启动 `fsc-rs.exe --preview-demo 30000`，轮询取 `MainWindowHandle`，`SetForegroundWindow` 置前台，注入 Ctrl 按下 → C 按下/抬起 → Ctrl 抬起。
   - 旧二进制：等待进程退出，记录退出码；新二进制：同上，回读 `crash-<pid>.log`。
6. 健康路径：新二进制 `--preview-demo 2500`（不注入按键），确认正常退出、无残留窗口/进程。

## 4. 期望与实际

### 4.1 单测

| 项 | 期望 | 实际 | 判定 |
| --- | --- | --- | --- |
| 基线 `cargo test --offline` | 与既有基线一致 | `test result: ok. 241 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` | PASS |
| 补丁后 `cargo test --offline` | 241 + 新增全绿 | `test result: ok. 244 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` | PASS |
| 改坏看红 · hook | 用例变红 | `crash log must be written by the hook: Os { code: 2, kind: NotFound, message: "系统找不到指定的文件。" }`；`0 passed; 1 failed` | 红记录成立 |
| 改坏看红 · 边界 | 用例变红 | `assertion left == right failed: left: 1, right: 0`；`1 passed; 1 failed` | 红记录成立 |

### 4.2 旧二进制 abort（真机对照 · 旧侧）

本轮复现（2026-12-11 20:14:10→16，pid 47272）：注入 `Ctrl+C` 后进程退出，退出码 `-1073740791`，两补码 `0xC0000409`（`STATUS_STACK_BUFFER_OVERRUN`，BEX64 subcode 7 = `FAST_FAIL_FATAL_APP_EXIT`，即 `__fastfail(7)` / abort）。

已归档的旧侧 WER 事件（Application 日志，事件 ID 1000，2026-12-11 18:07:25）原文：

```
出错应用程序名称： fsc-rs.exe，版本： 0.0.0.0，时间戳： 0x6b1bbfb7
出错模块名称： fsc-rs.exe， 版本： 0.0.0.0，时间戳： 0x6b1bbfb7
异常代码： 0xc0000409
错误偏移： 0x00000000005aabff
出错进程 ID： 0x4FD0
出错应用程序开始时间： 0x1DD89571076A403
Faulting 应用程序路径： C:\Users\VerNe\Desktop\fsc-rs\target\release\fsc-rs.exe
Faulting 模块路径： C:\Users\VerNe\Desktop\fsc-rs\target\release\fsc-rs.exe
Report ID： 831fd14f-2384-4878-9701-a13778bf752b
```

对应 dump：`C:\Users\VerNe\AppData\Local\CrashDumps\fsc-rs.exe.20432.dmp`，13,119,498 B，MD5 `AF9EDD81E6CAF341C8FD484DD6D66AA7`。旧 release 无 PDB，偏移 `0x5aabff` 当时无法离线符号化。

### 4.3 新构建（真机对照 · 新侧）

2026-12-11 20:15:31→37，pid 37952，注入 `Ctrl+C` 后进程退出，退出码 `0`（边界捕获 panic → 记录日志 → 关窗确定性失败，未再 abort）。

Crash log 路径：`%LOCALAPPDATA%\fsc-rs\crash-37952.log`（6,287 B，SHA256 `A15756B076E344D49E2A3DFCB25FD4EA524754D89AED27896F48CA5CC3A944DF`）。原文摘录：

```
=== panic 2026-12-11 20:15:36 pid=37952 ===
location: src\preview.rs:1293:28
payload: copy_from_slice: source slice length (8) does not match destination slice length (4)
backtrace:
  14: fsc_rs::preview::Preview::copy_selection
             at .\src\preview.rs:1293
  19: fsc_rs::preview::dispatch
             at .\src\preview.rs:1831
  26: fsc_rs::preview::wnd_boundary
             at .\src\preview.rs:1731
  27: fsc_rs::preview::wnd_proc
             at .\src\preview.rs:1744
  30: fsc_rs::preview::Preview::run
             at .\src\preview.rs:1659
  31: fsc_rs::main
             at .\src\main.rs:325
```

对照结论：同一触发路径（预览窗口 `Ctrl+C`），旧二进制 `0xC0000409` abort；新构建不 abort，且 crash log 直接给出 `file:line`（`src\preview.rs:1293:28`）、payload 与符号化 backtrace。健康 demo（不注入按键）退出码 `0`，无残留窗口/进程。

## 5. 偏差

- **本轮旧侧重跑未新增 WER 1000 事件 / dump**：20:14 那次 abort 在 Application 日志无新条目、CrashDumps 无新 dump（fastfail 路径下 WER 收集受本机配置/节流影响）；旧侧证据以 18:07:25 已归档的事件 1000 + dump 为准，本轮退出码 `0xC0000409` 作为旁证。
- **补充取证路径**：子代理无桌面接管权限，真机 GUI 未由 `omni_device_use` 操作；对照通过 `--preview-demo` 真实窗口 + 注入按键完成，与真实截图 → 预览链路的差异（焦点、消息队列时序）未在物理键盘下复核。
- **基线仍带 #52 根因**：本分支尚未合入 PR #56 对 `:1293` 的修复，因此新构建仍在同一位置触发 panic；边界把它转成可诊断的确定性关闭，而不是从源头避免。#52 合入后需按同一复现路径复跑健康对照。
- 样本 n=2（旧 / 新各 1），未外推到其它机型、其它 panic 路径；偏差口径 `未取得（n=2 无重复样本）`。

## 6. 结论

- 验收口径「任何 panic 都要落 `crash-<pid>.log`，含 `file:line`、payload、`Backtrace`，release 下可用」：已满足——新构建真机 panic 落盘，日志含位置 / payload / 符号化 backtrace。
- 验收口径「`release` 产物必须有可用于 dump 分析的符号文件」：已满足——`fsc_rs.pdb`（35,532,800 B）随 exe 产出；配合事件 1000 / minidump 可把偏移符号化到函数与行号。
- 验收口径「`catch_unwind` 只用于把 abort 转成可诊断的确定性失败，不静默继续绘制」：已满足——边界捕获后记录日志并 `DestroyWindow` 关窗；未新增自动重启窗口、未吞异常。
- 单测：244 passed / 0 failed（基线 241 + 新增 3）；两条改坏看红记录齐备。
- 根因收敛：已坐实一条确凿 abort 根因为 `src/preview.rs:1293` 的 `biSizeImage` 序列化越界（归 #52 / PR #56）；#53 记录的「闲置期间」触发是否同根因，仍待 #52 合入后闲置复跑确认。

## 7. 未覆盖与不确定

- 闲置（不按键）路径是否复现、是否与 `Ctrl+C` 链路同根因：本轮未做 ≥10 分钟闲置观察；需 #52 合入后按 issue 复现命令复测。
- 预览窗口之外的 panic 点（Draw 页独立线程 `draw-page`、捕获链路）未包边界；这些路径若 panic，默认行为仍可能 abort，本 PR 不宣称覆盖。
- 物理键盘 / 真实截图 → 预览链路的交互一致性未在本轮复核。
- PDB 为构建产物，不入库；分发包是否携带 PDB 由发布流程决定（本 PR 只保证 release 构建产出）。

## 8. 证据清单

原始日志 / dump / 二进制不入库（PIPE-EVID-005），仅记录存放路径与哈希。

| 文件 | 大小 | SHA256 / MD5 | 位置 |
| --- | --- | --- | --- |
| 新构建 crash log `crash-37952.log` | 6,287 B | SHA256 `A15756B076E344D49E2A3DFCB25FD4EA524754D89AED27896F48CA5CC3A944DF` | `%LOCALAPPDATA%\fsc-rs\` |
| 旧侧 dump `fsc-rs.exe.20432.dmp` | 13,119,498 B | MD5 `AF9EDD81E6CAF341C8FD484DD6D66AA7` | `%LOCALAPPDATA%\CrashDumps\` |
| 新构建 `fsc-rs.exe` | 9,907,200 B | 构建产物，未入库 | `.worktrees\target-53\release\` |
| 新构建符号 `fsc_rs.pdb` | 35,532,800 B | 构建产物，未入库 | `.worktrees\target-53\release\` |
| 复现脚本 `repro-53.ps1` | — | 出仓（agent 工作区） | `.sessions\38459684665625346\agents\s_000ZhBuME2c\` |
