# #9 Draw 页收尾：DFM 子控件几何、min size 与 e2e 就绪闸门 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4，rustc 1.97.0 / cargo 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-9`；未跑 `cargo fmt` |

## 2. 被测对象

- 基线 commit：`bb4bf49`（三次 rebase 最新 master，含 #47/#66/#63/#43/#72；本地基线 270 全绿）。
- 分支 / worktree：`fix/9-draw-nit` / `.worktrees/wt-9`。
- 对应 issue：#9；PR：#70；head commit `f5a2ebd`（代码提交；文档/台账随 PR 分支提交）。三次 rebase 与 master 仅生成索引冲突，代码两侧改动并存。
- 构建 profile：`cargo test --offline`（dev 测试 target）；未新增依赖。
- 被测行为项（7 条异质 NIT，先分类再动手）：
  1. NIT-1 动作列 OK/Cancel 几何偏离 DFM（`src/editor/host_ui.rs:1073/1079`）。
  2. NIT-2 min inner size 口径不一致：代码 `[900.0, 560.0]`（`src/editor/host.rs:357`），#7 记载 `900×480`。
  3. NIT-3 Bracket/Magnifier/LMarker/Marker 四工具由禁用说明改为已实现，缺真人复检登记。
  4. NIT-4 e2e 就绪闸门读错流：打点走 stdout，7 个 `tests/e2e-*.ps1` 启动循环在 stderr 匹配 `skeleton running`。
  5. NIT-5 延迟数字口径漂移（PR 77.6 ms / docs 28.0 ms / 评审实测 94.5 ms）。
  6. NIT-6 DFM 按钮缺失：`BntSaveAs`/`BntToClipboard`/`BntEditor` 未落地。
  7. NIT-7 卫生：dead_code/命名告警、未引用图、含本机路径截图。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行（263 全绿，与基线口径一致）。
2. 分类：逐条对照 issue 原文与现有分诊，在 PR「问题」段给出 NIT → 现状证据 → 处理决定表（本 PR 修 / 已覆盖 / 转决策记录 / 证据不足挂起）。
3. 打补丁：
   - NIT-1：按钮宽回 73，左缩对齐 DFM x=997（相对动作列 20 px），高度与垂直栈对齐 DFM；新增几何回归测试。
   - NIT-4：抽 `readiness_marker()` 单一来源，标记/槽位表/退出提示改 `eprintln!`；新增通道格式回归测试。
   - NIT-7：全仓 Grep 确认无生产调用、无 `#[allow(dead_code)]` 掩盖的活跃调用后，清理死代码与命名告警；删除未引用孤儿图 `toolbar-before.png`。
   - NIT-3/NIT-5：更新 `docs/UI-UX-ALIGNMENT.md`（四工具 [U] 假设登记 §5.1 真人复检清单；延迟口径改为「本机单次测量、机器相关」，不写固定值）。
4. 改坏看红（PIPE-CI-002）：每条变异后只跑受影响用例，贴原始输出，再还原复跑全量转绿。
5. 样本次数：单测 1 轮基线 + 1 轮补丁后全量；变异红各 1 轮；n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 基线

原始周期基 `86174c2`：`cargo test --offline` → `test result: ok. 263 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`。
三次 rebase 基 `bb4bf49`（含 #47/#66/#63/#43/#72）：本地基线 `test result: ok. 270 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`。

判定：PASS（两轮基线均全绿）。

### 4.2 NIT-1 变异 · 按钮几何（红）

变异：常量回退 88.0 / 28.0 / 24.0（原实现口径）。命令：`cargo test --offline action_column_buttons_match_the_dfm_rectangles`

```
running 1 test
test editor::host::host_ui::tests::action_column_buttons_match_the_dfm_rectangles ... FAILED

failures:

---- editor::host::host_ui::tests::action_column_buttons_match_the_dfm_rectangles stdout ----
thread 'editor::host::host_ui::tests::action_column_buttons_match_the_dfm_rectangles' (56424) panicked at src\editor\host_ui.rs:3067:9:
assertion `left == right` failed
  left: 88.0
 right: 73.0
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 263 filtered out; finished in 0.03s
```

判定：红记录成立 —— 宽度偏离 DFM 73 px 被几何断言捕获。还原后转绿。

### 4.3 NIT-4 变异 · 就绪标记通道（红）

变异：标记串改为 `skeleton up, 3 hotkey slot(s):`（偏离 e2e stderr 正则）。命令：`cargo test --offline readiness_marker_matches_the_e2e_stderr_regex`

```
running 1 test
test shell::tests::readiness_marker_matches_the_e2e_stderr_regex ... FAILED

failures:

---- shell::tests::readiness_marker_matches_the_e2e_stderr_regex stdout ----
thread 'shell::tests::readiness_marker_matches_the_e2e_stderr_regex' (46304) panicked at src\shell.rs:1382:9:
marker: skeleton up, 3 hotkey slot(s):
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 263 filtered out; finished in 0.00s
```

判定：红记录成立 —— 标记格式偏离 e2e stderr 匹配被断言捕获。还原后转绿。

### 4.4 还原后全量（绿，三次 rebase 基 `bb4bf49`）

命令：`cargo test --offline`

```
test result: ok. 271 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.72s
```

判定：PASS（master 基线 270 + 本 PR 净 +1：新增 2 条回归用例，删除 1 条被清路径的回环测试）。原始周期在基 `86174c2` 上全量为 264 passed（finished in 0.72s），红/绿变异记录见 4.2/4.3。

### 4.5 head CI（run 48884966887，`build` success）

```
running 271 tests
test result: ok. 271 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.53s
```

CI 链接：https://github.com/ID-VerNe/fsc-rs/actions/runs/48884966887

> 说明：CI 以 PR merge-ref（head 并入当时 master `bb4bf49`，含 #47/#66/#63/#43/#72）构建，271 = master 既有 270 + 本 PR 净 +1；本地离线全量同口径 271，未外推其它机型 / 版本。

## 5. 偏差

- 本轮为 headless 单测取证，n=1；未在物理桌面目视按钮几何、就绪打点通道与四工具真人观感，该部分留待 Verifier 真机回签（`st/verify-pending · needs-live-verify`）。
- NIT-2 min inner size 480 vs 560 属口径决策，本 PR 未改 `host.rs:357`，已在 issue #9 留评论列选项与影响，待产品/用户拍板后另单处理。
- NIT-6（DFM 按钮缺失）与 NIT-7 含路径截图：当前环境无原程序 DFM 文件或实机截图，证据不足挂起；未猜实现、未补占位、未做猜测性裁切。

## 6. 结论

- `pass`（headless 回归口径）：NIT-1 按钮几何、NIT-4 就绪流 stderr 两条可判定代码缺口已修，红绿齐全；NIT-7 可判定死代码/命名告警已清理，孤儿图已删。
- NIT-3/NIT-5 文档项已更新并在 PR「验收对照」给改前→改后对照；NIT-2 待决策、NIT-6/NIT-7 挂起，均未在本 PR 闭环，不关单。

## 7. 未覆盖与不确定

- 未跑真实截图 → 预览 → Draw 往返链路的目视；未验按钮在 480/560 两种高度下的截断换行（NIT-2 决策项）。
- 被删符号均经全仓 Grep 确认无生产调用；`Panel::Info`、`ShapeKind::RoundRect` 等原程序预留状态保留并标注。测试专用工具（`renumber_all`、`dib24_to_rgba`、`RgbaImage::get_rgb/crop`、`Canvas::new`、`Tool::ALL/setting_id/from_setting_id`、`PageId::ALL`、`Kind::image_en_kind`、`Dash::code/from_code`、`Style::transparency255/from_transparency255`、`FrozenDesktop::pixel`）有单测覆盖，非测试 build 告警属既有测试工具债务，留待后续专门清理。
- 100 ms 阈值余量约 5.5 ms 为按评审实测 94.5 ms 估算，另立跟进单，本 PR 未改阈值。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 基线测试日志 `baseline-test.log` | 出仓（agent 工作区，不入库） | `.worktrees/wt-9/` |
| NIT-1 红日志 `red-9a.log` | 出仓 | `.worktrees/wt-9/` |
| NIT-4 红日志 `red-9d.log` | 出仓 | `.worktrees/wt-9/` |
| 还原后绿日志 `green-test.log` | 出仓 | `.worktrees/wt-9/` |
| 编译/clippy 告警 `build-warnings.log`、`clippy-capped.log` | 出仓 | `.worktrees/wt-9/` |
| CI 原始日志 `ci-run.log` | 出仓 | `.worktrees/wt-9/` |








