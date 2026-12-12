# #51 Ctrl+S 保存成功后关闭 Draw 取证摘要（证据入库）

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 5.1 跑 E2E；cargo / rustc 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-51b`、`CARGO_INCREMENTAL=0`、`RUSTC_WRAPPER=''`；本 PR 无代码改动、无新增 cargo 依赖 |

## 2. 被测对象

- 取证基线 commit：`690fcca387753cec2348faf85da48a28dd45b06d`（origin/master，PR #84 合并）；本 PR 基于后续 master `ead1c99` 入库台账，不夹带产品代码改动。
- 分支 / worktree：`test/51-save-close-evidence` / `.worktrees/wt-51a`。
- 对应 issue：#51；本 PR 为证据入库，无独立产品 PR。
- 取证 release exe：`target-51b/release/fsc-rs.exe`，9,893,888 B，SHA256 `BB39528E2A131A09E85CFC528594B21A597C162B9169396A411E7FB7D7E0CAB1`。
- 被测行为项：
  1. Ctrl+S 武装「保存后关闭」；保存成功（`Result::Saved`）后才关闭 Draw 并发 `Accepted`，预览恢复。
  2. 保存失败 / 对话框取消：解除武装、不关 Draw、不发 `Saved`。
  3. 关闭条件由单测守护；变异（无条件关闭）应让失败用例变红。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录 278 passed / 0 failed（与 #48/#77 基线一致）。
2. 目标用例：`save_then_close_closes_only_after_a_successful_save`、`save_then_close_failure_keeps_the_window_open_and_disarms`、`draw_page_stays_open_until_saved_reply_arrives`。
3. 变异红：把 `SaveThenClose::finish` 改成不论成败都挂延迟关闭，复跑失败用例看红；随后还原，复跑全量转绿。
4. release 本机 E2E：WindowFlow、Save（显式 `FSC_RS_OUT`）、Save -DefaultSavePath -ConfirmSavePath（确认落盘分支）；报告目录 `tests/out/acceptance/<时间戳>`。
5. 样本次数：单测基线 1 轮 + 补丁后全量 1 轮；E2E 每场景 1 轮，n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 单测 + 变异红（绿 / 红）

- 还原后全量：

```
test result: ok. 278 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s
```

- 变异红：`finish` 改为 `let _ = saved; self.pending_close = true; true` 后，failure 用例 FAILED：

```
thread 'editor::host::tests::save_then_close_failure_keeps_the_window_open_and_disarms' panicked at src\editor\host.rs:1319:9:
assertion failed: !gesture.finish(false)
test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 276 filtered out; finished in 0.01s
```

变异已还原，还原后 278/0 全绿。

### 4.2 release E2E（取证 exe `BB39528E…D0CAB1`）

| 场景 | 结果 | 报告目录（`tests/out/acceptance/`） |
| --- | --- | --- |
| Save（显式 `FSC_RS_OUT`） | 6/6 PASS：process-alive、file-created、file-nonempty (2,574,547 B)、preview-restored、preview-foreground、draw-hidden | `20261212-190547` |
| Save -DefaultSavePath（确认落盘分支） | 6/6 PASS：dialog-visible、dialog-confirm (2,578,263 B)、process-alive、draw-hidden、preview-restored、file-nonempty | `20261212-191029` |
| WindowFlow | 4/4 PASS：preview-visible、preview-foreground、draw.foreground、preview-hidden | `20261212-190610` |

确认落盘注入路径：`#32770` → 递归枚举后代定位文件名列 `Edit`（排除地址栏 id 41477）→ `WM_SETTEXT` 写完整路径 → Save 按钮 id 1 `BM_CLICK`。

## 5. 偏差

- n=1，E2E 单轮本机样本；未在物理多机型 / 多分辨率复测，未做 A/B/A 三次比对。
- 生产 `Cancelled → disarm / 不发 Saved` 分支缺直接驱动生产分支的 headless 单测（现有测试只覆盖状态机），跟踪 #85。
- 仓内 harness 确认落盘注入的可重复稳定性跟踪 #86；本单取证走临时探针，未入库。

## 6. 结论

未发现新代码缺口：`save_then_close` 语义只在 `Saved` 到达后生效，失败 / 取消不关 Draw。申请独立 Verifier 回签，`needs-live-verify` 保持，本单在最终回签通过前不关单。

未闭环项：#52 选区剪贴板 DIB；#83 选区注入 harness；#85 `disarm` headless 兜底；#86 harness 确认落盘注入升级。本 PR 不关闭 issue #51。

## 7. 未覆盖与不确定

- 未测高 DPI / 多显示器跨屏下保存关闭链路；未改截图 / 剪贴板裁剪算法。
- 无控制台句柄下的强制 panic / 长稳观测不在本单范围（归 #77/#88 真机回签）。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 三场景 E2E RESULT.md / 进程日志 / 窗口截图 | 见 4.2 表目录；原始日志出仓 | 出仓：`.worktrees/wt-51b/tests/out/acceptance/20261212-1905*` |
| 取证 release exe `BB39528E…D0CAB1` | SHA256 `BB39528E2A131A09E85CFC528594B21A597C162B9169396A411E7FB7D7E0CAB1` | 出仓：`.worktrees/target-51b/release/fsc-rs.exe` |

- 原始日志 / 截图不入库（PIPE-EVID-005），仓内只留摘要、关键行与上表哈希定位。
