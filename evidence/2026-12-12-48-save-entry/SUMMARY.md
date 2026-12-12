# #48 保存路径可见性 / 默认另存为入口 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 5.1 跑 E2E；cargo / rustc 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-48b`、`CARGO_INCREMENTAL=0`、`RUSTC_WRAPPER=''`；未新增 cargo 依赖；未在主工作区改动 |

## 2. 被测对象

- 基线 commit：`b7607e724411cf60cc0cd2a347579459cb8eedd2`（origin/master，PR #81 合并）。
- 分支 / worktree：`fix/48-save-entry` / `.worktrees/wt-48b`。
- 对应 issue：#48；PR：[#84](https://github.com/ID-VerNe/fsc-rs/pull/84)；代码提交 `90a5a038040a5ef1dfb021ae3778fbbe48ed804b`。
- 构建 profile：`cargo test --offline`（dev 测试 target）；release 本机 E2E exe：`target-48b/release/fsc-rs.exe`，SHA256 `42D314FD88B36BB5D491CC642FFFB3912F9CDF4565303BA5C10081BD09D61B3E`，9,893,888 B。
- 被测行为项：
  1. 无 `FSC_RS_OUT` 时 Ctrl+S 走另存为对话框；取消不落盘、保留 Draw、解除保存后关闭武装、状态条双语文案。
  2. 保存成功后回写所选路径父目录，下次对话框初始目录取该目录；优先级：`FSC_RS_OUT` → 上次保存目录 → 对话框默认目录。
  3. 显式 `FSC_RS_OUT` 直存路径行为不变（`Save` 显式 6/6 不回归）。
  4. 回归单测：取消不发 `Saved` / 不挂延迟关闭；父目录提取；对话框种子目录；env 覆盖 > 对话框选定 > 取消。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录 275 passed / 0 failed（与 #78 回签基线一致）。
2. 打补丁后 `cargo test --offline` 全量；`cargo fmt --all -- --check` 无差异；`cargo clippy --all-targets`（`RUSTFLAGS=--cap-lints warn`）无本单新增告警。
3. `cargo build --release --offline`，用 PowerShell 5.1 复跑：WindowFlow、Save（显式）、Save -DefaultSavePath（取消分支）、Save -DefaultSavePath -ConfirmSavePath（确认落盘分支）；报告目录 `tests/out/acceptance/<时间戳>`。
4. 样本次数：单测基线 1 轮 + 补丁后全量 1 轮；E2E 每场景 1 轮，n=1，未外推其它机型 / 版本。冷启动声明：每个场景由 `Start-App` 冷启动独立进程，场景间无残留 `fsc-rs.exe`。

## 4. 期望与实际

### 4.1 单测（绿）

命令：`cargo test --offline`

```
test result: ok. 278 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.89s
```

新增 3 条：`cancelled_save_dialog_keeps_page_open_and_sends_no_saved`、`parent_dir_extracts_parent_folder`、`save_dialog_seed_uses_last_saved_directory`。

### 4.2 release E2E（最终 exe `42D314FD…`）

| 场景 | 结果 | 报告目录（`tests/out/acceptance/`） | RESULT.md SHA256（前 16） |
| --- | --- | --- | --- |
| WindowFlow | PASS 4/4（预览可见/前台、Draw 前台、预览隐藏） | `20261212-180438` | `8A4707083D1F95EF` |
| Save（显式 `FSC_RS_OUT`） | PASS 6/6：进程存活、落盘 2,954,692 B、预览恢复/前台、Draw 隐藏 | `20261212-180355` | `BD09BC77D50D6AC2` |
| Save -DefaultSavePath（取消分支） | PASS 5/5：对话框可见、已取消、进程存活、Draw 保留、无新落盘文件 | `20261212-180417` | `452A1CC30CF7E290` |
| Save -DefaultSavePath -ConfirmSavePath | `save.dialog-confirm` SKIP：Common Dialog 文件名框注入不稳定，未检测到落盘文件，按口径记 SKIP，不伪造 PASS；其余 5 项同取消分支 | `20261212-180456` | `34E1B4368FEA9AFE` |

### 4.3 基线对照（master 未打补丁，release `FBA8F514…`）

基线 `Save -DefaultSavePath`：进程存活，但旧脚本仍在 `%TEMP%` 找 `fsc-rs-saved-*.png`，落盘/预览恢复 4 项 FAIL；产品行为在 #78 后已不静默退出，默认入口取证口径随本单脚本双口径改写。

## 5. 偏差

- n=1，E2E 单轮本机样本；未在物理多机型 / 多分辨率复测，未做 A/B/A 三次比对。
- 确认落盘分支：Common Dialog 编辑框 SendKeys 注入在本机不稳定，未在本单闭环；显式路径保存链路已由 `Save` 6/6 覆盖，对话框内确认落盘的真机回签留待稳定 harness / 独立回签。
- EscapeClose / RoundTrip / Copy / CopyNoSelection 本单未重跑，沿用 #78 回签结果（见 `evidence/2026-12-12-78-shell-lifecycle/SUMMARY.md`）。

## 6. 结论

`pass`（限本单保存路径可见性口径）：无 env 时进入另存为对话框；取消保留 Draw、不发 `Saved`、无静默 temp 落点；保存成功回写父目录作为下次对话框种子；显式 `FSC_RS_OUT` 直存无回归。

未闭环项：对话框内确认落盘的注入自动化（本单 SKIP）；#51 保存成功后关闭 Draw 的真机回签；#52 选区剪贴板 DIB；#83 选区注入 harness。本 PR 不关闭 issue #48。

## 7. 未覆盖与不确定

- 未测高 DPI / 多显示器跨屏下对话框初始目录与文件名框行为；未改截图 / 剪贴板裁剪算法。
- 对话框确认落盘路径的端到端真机取证待注入稳定后补；当前以显式路径 `Save` 链路边证。
- release exe 的 Windows 子系统与 PE `Subsystem=2` 门禁归 #77，本轮未触碰。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 四场景 E2E RESULT.md / 进程日志 / 窗口截图 | 见 4.2 表 RESULT.md 哈希；原始日志出仓 | 出仓：`.worktrees/wt-48b/tests/out/acceptance/20261212-1803*` |
| release exe `42D314FD…D61B3E` | SHA256 `42D314FD88B36BB5D491CC642FFFB3912F9CDF4565303BA5C10081BD09D61B3E` | 出仓：`.worktrees/target-48b/release/fsc-rs.exe` |
| CI 日志 | 见 PR 正文「测试」段 `gh pr checks` 原文 / actions run 链接 | 见 PR 正文 |

- 原始日志 / 截图不入库（PIPE-EVID-005），仓内只留摘要、关键行与上表哈希定位。
