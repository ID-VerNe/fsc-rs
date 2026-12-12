# #77 release 子系统 / 控制台窗口 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 5.1 跑 E2E；cargo / rustc 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-77`、`CARGO_INCREMENTAL=0`、`RUSTC_WRAPPER=''`；未新增 cargo 依赖；未在主工作区改动 |

## 2. 被测对象

- 基线 commit：`690fcca387753cec2348faf85da48a28dd45b06d`（origin/master，PR #84 合并）。
- 分支 / worktree：`fix/77-windows-subsystem` / `.worktrees/wt-77`。
- 对应 issue：#77；PR：[#87](https://github.com/ID-VerNe/fsc-rs/pull/87)；代码提交 `149e69d470d080f5b76ed37fa7c06cd303b76711`；CI run `48973184382`（build pass，5m36s）；PR checks 见 https://github.com/ID-VerNe/fsc-rs/pull/87/checks 。
- 构建 profile：`cargo test --offline`（dev 测试 target）；release 本机 E2E exe：`target-77/release/fsc-rs.exe`，SHA256 `07E49DB484203CC0EB54595A22A7350522B82BEE419F64A261B06A979ED19A71`，9,894,400 B。
- 被测行为项：
  1. release 链接为 Windows GUI 子系统，启动不再附带黑色控制台窗口；debug 保留 Console 便于开发读日志。
  2. GUI 子系统下启动日志 / DPI / 热键注册 / `[draw]` 跟踪等 `eprintln!`/`println!` 不炸进程；panic hook 仍写 `%LOCALAPPDATA%\fsc-rs\crash-<pid>.log`。
  3. PE 头子系统断言进入 E2E preflight（失败即 FAIL，不跳过）与 CI release 门禁；harness 旧 `FindConsole` 兜底删除。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录 278 passed / 0 failed（与 #48/#51 基线一致）。
2. 打补丁后 `cargo fmt --all -- --check` 无差异；`cargo clippy --all-targets`（`RUSTFLAGS=--cap-lints warn`）无本单新增告警；`cargo test --offline` 全量。
3. `cargo build --release --offline`，用 PowerShell 5.1 复跑：WindowFlow、Save（显式 `FSC_RS_OUT`）、Save -DefaultSavePath（取消分支）；报告目录 `tests/out/acceptance/<时间戳>`。
4. 样本次数：单测基线 1 轮 + 补丁后全量 1 轮；E2E 每场景 1 轮，n=1，未外推其它机型 / 版本。冷启动声明：每个场景由 `Start-App` 冷启动独立进程，场景间无残留 `fsc-rs.exe`。

## 4. 期望与实际

### 4.1 门禁原始输出

- `cargo fmt --all -- --check`：退出码 0（无 diff）。
- `cargo test --offline`：

```
test result: ok. 278 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.53s
```

- `cargo clippy --all-targets`（`RUSTFLAGS=--cap-lints warn`）：退出码 0；133 条历史 warn 级告警（与基线一致，归 #75 分批清理），本单无新增。
- `scripts/check-assets.ps1 -All`：待检 138 个文件，未发现违规。

### 4.2 PE 头 before / after

| 阶段 | 被测 exe | Subsystem | 判定 |
| --- | --- | --- | --- |
| before（master `690fcca` 构建） | `target-51b/release/fsc-rs.exe`，9,893,888 B，SHA256 `BB39528E…D0CAB1` | `3 (Windows Console)` | 门禁失败（期望 2） |
| after（本单 release 构建） | `target-77/release/fsc-rs.exe`，9,894,400 B，SHA256 `07E49DB4…19A71` | `2 (Windows GUI)` | 门禁通过（退出码 0） |

脚本读取路径：MZ → `e_lfanew`(0x3C) → PE 签名 → OptionalHeader，`Subsystem` 位于 OptionalHeader 偏移 0x44（PE32 / PE32+ 一致）。

### 4.3 release E2E（最终 exe `07E49DB4…`）

| 场景 | 结果 | 报告目录（`tests/out/acceptance/`） | RESULT.md SHA256（前 16） |
| --- | --- | --- | --- |
| WindowFlow | PASS：`release.subsystem` Subsystem=2；`release.no-console` 无控制台宿主窗口；预览可见/前台；Draw 前台；预览隐藏（4/4） | `20261212-193229` | `2A5BB9A3F9B7104A` |
| Save（显式 `FSC_RS_OUT`） | PASS 6/6：进程存活、落盘 2,794,778 B、预览恢复/前台、Draw 隐藏；`release.no-console` PASS | `20261212-193251` | `C9474AAD94537D5B` |
| Save -DefaultSavePath（取消分支） | PASS 5/5：对话框可见、已取消、进程存活、Draw 保留、无新落盘文件；`release.no-console` PASS | `20261212-193313` | `2C4B80C038932656` |

`00-panel.png`：主面板 `FastStone Capture` 可见，画面无黑色控制台窗口。三场景 `proc-*.err.log` 仅含启动 / 热键注册 / freeze 重试 / `[draw]` 跟踪，无 panic、无 abort 记录。

### 4.4 crash 日志写入

panic hook 经 `write_crash_log` 直接写文件系统（不依赖 stdout/stderr 句柄）；单测 `hook_writes_crash_log_with_location_payload_and_backtrace` 起线程 panic，校验 `crash-<pid>.log` 含 payload、`location:`、`backtrace:`、`main.rs`，随 278/0 通过。本单未在 release 实机强制制造 P0 panic。

## 5. 偏差

- n=1，E2E 单轮本机样本；未在物理多机型 / 多分辨率 / 无句柄纯双击场景做长稳观测。
- E2E 经管道重定向 stdout/stderr，启动日志写入管道成功；无控制台句柄时 Rust std 对写入失败吞错，不 panic——该行为由本机三场景进程全程存活旁证，未在 release 上强制触发 panic 取证。
- EscapeClose / RoundTrip / Copy / CopyNoSelection 本单未重跑，沿用 #78 回签结果（见 `evidence/2026-12-12-78-shell-lifecycle/SUMMARY.md`）。

## 6. 结论

`pass`（限本单 release 子系统口径）：release 为 Windows GUI 子系统，启动无控制台窗口；PE 子系统断言进入 E2E preflight 与 CI release 门禁；旧 `FindConsole` 兜底删除；保存主路径无回归；crash 日志写入仍由单测守护。

未闭环项：无控制台句柄下的长稳 / 强制 panic 取证留待独立 Verifier 真机回签；#52 选区剪贴板 DIB；#83 选区注入 harness；#85 `disarm` headless 兜底；#86 harness 确认落盘注入升级。本 PR 不关闭 issue #77。

## 7. 未覆盖与不确定

- 未测高 DPI / 多显示器跨屏下启动子系统与面板位置；未改截图 / 剪贴板裁剪算法。
- CI 新增 release 构建步的实际耗时与缓存命中，以 PR checks 为准。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 三场景 E2E RESULT.md / 进程日志 / 窗口截图 | 见 4.3 表 RESULT.md 哈希；原始日志出仓 | 出仓：`.worktrees/wt-77/tests/out/acceptance/20261212-1932*` |
| release exe `07E49DB4…19A71` | SHA256 `07E49DB484203CC0EB54595A22A7350522B82BEE419F64A261B06A979ED19A71` | 出仓：`.worktrees/target-77/release/fsc-rs.exe` |
| CI 日志 | 见 PR 正文「测试」段 `gh pr checks` 原文 / actions run 链接 | 见 PR 正文 |

- 原始日志 / 截图不入库（PIPE-EVID-005），仓内只留摘要、关键行与上表哈希定位。
