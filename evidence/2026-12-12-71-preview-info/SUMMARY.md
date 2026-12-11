# #71 预览信息条去除无依据的对象计数 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4，rustc / cargo 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-71`；未跑 `cargo fmt`（#38 全仓未 rustfmt 基线）；未新增 cargo 依赖 |

## 2. 被测对象

- 基线 commit：`adddcf6`（origin/master，合并 PR #63）。
- 分支 / worktree：`fix/71-preview-info` / `.worktrees/wt-71`。
- 对应 issue：#71；PR：#72。
- 构建 profile：`cargo test --offline`（dev 测试 target）。
- 被测行为项：
  1. `src/preview.rs` 预览信息条第三行原拼接 `  {dims}     1 <draw.col_objects>`，数字写死 `1`；预览只持有栅格化位图，不持有 Draw 页对象列表，计数语义不成立。
  2. `draw.col_objects` 在业务侧仅剩 Draw 页列标签一处调用（`src/editor/host_ui.rs:1105`），复核不得误删该调用点。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行（268 全绿，与基线口径一致）。
2. 打补丁：抽出纯函数 `info_line(dims: &str) -> String`，第三行只保留本地化尺寸段；调用点只负责构造 `dims`；新增单测遍历 `Lang::ALL`（EN/ZH 双表）断言含尺寸、不含 `draw.col_objects` 键名、不含 `Objects` / `对象` 标签、不含裸 ` 1 ` 片段，整行严格等于 `  {dims}`。
3. 改坏看红（PIPE-CI-002）：临时把写死计数加回 `info_line`（恢复 `format!("  {dims}     {} {}", 1, t("draw.col_objects"))`），只跑受影响用例，贴原始输出，再还原复跑全量。
4. 还原后全量 `cargo test --offline` 转绿；推送后核对 CI `build`（clippy / test / 资产门）。
5. 样本次数：单测 1 轮基线 + 1 轮补丁后全量；变异红 1 轮；n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 基线（未打补丁）

命令：`cargo test --offline`

```
running 268 tests
test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s
```

判定：PASS（与既有 268 基线一致）。

### 4.2 变异 · 把写死对象计数加回（红）

命令：`cargo test --offline info_line`

```
running 1 test
test preview::tests::info_line_carries_dimensions_only_without_object_count ... FAILED

failures:

---- preview::tests::info_line_carries_dimensions_only_without_object_count stdout ----

thread 'preview::tests::info_line_carries_dimensions_only_without_object_count' (25292) panicked at src\preview.rs:2586:13:
assertion `left == right` failed
  left: "  1024 × 768 像素     1 对象"
 right: "  1024 × 768 像素"

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 268 filtered out; finished in 0.00s
```

判定：红记录成立 —— 计数段被加回后，ZH 分支左串多出 `     1 对象`，被「整行等于尺寸串」断言捕获；标签 / 裸数字断言同批钉住该回归。

### 4.3 还原后全量（绿）

命令：`cargo test --offline`

```
running 269 tests
test result: ok. 269 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.77s
```

判定：PASS（268 基线 + 1 条新增信息条用例）。

### 4.4 CI（run 48871831812，`build` success）

```
running 269 tests
test result: ok. 269 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.71s
```

资产 / 隐私门：

```
检查结束: 未发现违规。
```

CI 链接：https://github.com/ID-VerNe/fsc-rs/actions/runs/48871831812

## 5. 偏差

- 本轮为 headless 单测取证，n=1；未在物理桌面目视中英两套信息条渲染，也未走「Draw 画 3 对象 → 保存 → 预览」往返，该部分留待 Verifier 真机回签（`st/verify-pending · needs-live-verify`）。
- 未采用候选 2（改显 zoom%）：缩放百分比已在底部状态条显示（`src/preview.rs` status strip `format!("{:.0}%", self.zoom)` / `tb.fit`），第三行再显示属于重复；格式 / 位深在 `Preview` 上没有现成量可取，取它需要新字段与 plumbing，超出最小改动范围。
- 未采用候选 3（对象列表随 `Saved` 事件传入预览窗）：跨窗状态改动大，issue 本身标注不建议本次做；如后续产品确需预览对象数，另立 issue 处理。

## 6. 结论

- `pass`（headless 回归口径）：预览信息条第三行不再拼接写死的 `1` 与 `draw.col_objects` 标签，只保留本地化尺寸；新增用例在 EN/ZH 双表钉住「含尺寸、无对象标签、无裸计数片段」契约，红绿齐全。
- 真机观感（任意截图预览读条、Draw 3 对象保存后预览不再声称「1 个对象」、中英各看一次无残留）未在本轮闭环，归 #71 回签清单，不关单。

## 7. 人工回签步骤（headless 无法覆盖）

1. 打开任意截图进入预览窗，读信息条第三行：只显示尺寸（EN `W x H px` / ZH `W × H 像素`），不出现「1 个对象」/ `1 objects`。
2. 在 Draw 里画 3 个对象保存后再预览，确认信息条文字不再声称「1 个对象」。
3. 中文、英文界面各看一次：英文界面不出现中文残留，中文界面不出现英文残留。

## 8. 未覆盖与不确定

- 未验高 DPI / 窗口缩放变化下第三行排版（沿用既有 GDI 坐标与 `TextOutW`，未引入新的布局测量）。
- 未改动预览工具栏档位（#47 刚落地）、捕获 / 保存链路与 Draw 编辑模型（issue 非目标）。
- `draw.col_objects` 键保留登记，仅因 Draw 页列标签仍在使用；预览侧调用点已移除。

## 9. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 基线测试日志 `baseline-test.log` | 出仓（agent 工作区，不入库） | `.worktrees/wt-71/` |
| 变异红日志 `red-count-restored.log` | 出仓 | `.worktrees/wt-71/` |
| 还原后绿日志 `green-test.log` | 出仓 | `.worktrees/wt-71/` |
| CI 日志（run 48871831812） | 出仓 | GitHub Actions |
