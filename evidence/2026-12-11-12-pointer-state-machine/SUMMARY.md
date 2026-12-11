# #12 画布指针状态机补全 — 实现侧静态 + 单测证据

对应 issue #12、本 PR。本 SUMMARY 为 Implementer 会话取证；真机物理交互回签由独立 Verifier 在回签阶段完成（PIPE-MERGE-004），本会话不伪造实测。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4，rustc 1.97.0 / cargo 1.97.0 |
| 仓库 worktree | `.worktrees/wt-12`，分支 `fix/12-pointer-state`，基于 `origin/master` = `eb71015` |
| 构建 profile | 本机 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-12`，`RUSTC_WRAPPER=''`、`CARGO_INCREMENTAL=0` |
| 显示 | 系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 单测进程内序列，无 GUI 循环；本会话 UI 自动化不可用，未驱动 egui 画布 |

## 2. 被测对象

- `src/editor/host_ui.rs`（画布输入段）：补全「按下 → 移动 → 松开」穷尽状态机。
  - 按下帧：`any_pressed() && button_down(Primary)`，命中 `canvas_rect` 才调 `on_pointer_down`。
  - 松开帧：`any_released() && button_released(Primary)`，只要 Board 手势在飞就调 `on_pointer_up`，位置取 `latest_pos()`（回退 `interact_pointer_pos()`，再回退按下位置）；不再依赖 `drag_stopped()`（纯点击不会置位）。
  - 拖拽帧：非按下、手势在飞且 `c_resp.dragged()` 才调 `on_pointer_drag`。
- `src/editor/board.rs`（pointer 状态机与命中优先级）：
  - 新增 `pointer_held`（手势在飞标记）与 `press_local`（按下位置，松开回退）；`is_pointer_held()` / `press_local()` 访问器。
  - 命中优先级链保持显式：8 手柄（`handle_at` + `handle_tol()`）→ 橡皮擦 / 填充 / 选画布 / armed 建形 → 对象本体（`select_at`）→ 橡皮筋。
  - `on_pointer_up` 收干所有状态分支（Creating / Dragging / Resizing / RubberBand / SelDraw / TextEditing / Idle），末尾清 `pointer_held`；`on_escape` 中断在飞手势时同步清标记。

## 3. 方法

1. 基线：在未打补丁的 `eb71015` 上跑 `cargo test --offline`，记录通过数。
2. 补丁：按第 2 节改 `host_ui.rs` / `board.rs`，补 Board 级输入序列单测（不需要窗口）。
3. 转绿：重跑全量 `cargo test --offline`。
4. 改坏看红：临时把手柄分支的 `State::Resizing` 改为 `State::Dragging`，确认手柄用例变红；随后还原，重跑转绿。
5. 未做：窗口级点击/拖拽/手柄实测（UI 自动化不可用）；真机复测步骤见 PR「验收对照」段。

## 4. 期望与实际

### 4.1 门禁原始输出

- 基线（base `eb71015`，未打补丁）：

```
test result: ok. 246 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s
```

- 补丁后（最终绿）：

```
test result: ok. 249 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s
```

### 4.2 新增单测（`src/editor/board.rs`，`mod tests`）

- `click_blank_click_reselects_the_same_object`：点选对象 → 点空白取消 → 再点同一对象重新选中；每段结束 `state == Idle`、`pointer_held == false`。
- `plain_click_leaves_no_drag_state_or_undo_entry`：按下不移动直接松开，回 Idle、几何不变、无 undo 检查点。
- `all_eight_handles_resize_their_expected_edges`：8 个手柄逐个按压进入 `Resizing`，并按各自语义方向改对应边（角点动两轴、边中动一轴）；松开回 Idle。

### 4.3 改坏看红记录

临时改动（`board.rs` 手柄分支）：`self.state = State::Resizing` → `self.state = State::Dragging`。

```
test editor::board::tests::all_eight_handles_resize_their_expected_edges ... FAILED

---- editor::board::tests::all_eight_handles_resize_their_expected_edges stdout ----
thread '...' panicked at src\editor\board.rs:4205:13:
assertion `left == right` failed: handle 0 must grab on press
  left: Dragging
 right: Resizing

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 248 filtered out
```

还原后重跑：249 passed / 0 failed（见 4.1 最终绿）。

### 4.4 未在单测覆盖的部分

- egui 输入事件帧序（`pressed` / `dragged` / `released` 的真实触发时序）只能在窗口里观察；本 PR 的 Board 级序列把状态契约固定下来，帧序由 host 状态机分支保证。
- 真机点选出框、8 手柄拖动方向与保持、125%/150% DPI 命中不偏移，需回签阶段物理交互复测。

## 5. 偏差

- 测量型偏差：**未取得真机样本**（n=1，无实机拖拽/点击数据）；单测通过只证明逻辑分支，不等于行为已验证（PIPE-IMPL-003）。
- 基线红：issue 症状签名（第二次点不中、手柄不抓）的红色表现只在窗口级路径可复现；本会话无窗口自动化，故以「改坏看红」记录（4.3）作为测试有效性证据，未伪造基线真机红。

## 6. 结论

**未通过（待真机物理交互回签）** — 静态走读 + 单测证据齐全：基线 246 / 0，补丁后 249 / 0，新增 3 条 Board 序列用例，改坏看红 1 条后还原转绿。issue 验收要求的真实点击/拖拽/手柄缩放保持与 DPI 命中，留待独立 Verifier 按 PR 步骤回签。

## 7. 未覆盖与不确定

- 未实测对象拖动后的像素位移与 bbox 还原。
- 未实测 8 个手柄在真实指针下的抓取热区与缩放方向数值。
- 未测方向键微移、Delete 删除、滚轮缩放/滚动与本改动的交互（明确不在本 PR 范围）。
- #10 正在并行改绘制基准；本 PR 只动交互状态机，未改 `host.rs` 选中框/橡皮筋绘制、未改 `model.rs` 的 `HANDLES` 语义、未动 zoom/滚动与 `raster.rs`。

## 8. 证据清单

外部目录（出仓，不入 git）：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZuZVcAQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| cargo-test-base.log | `92CD35067072BAED…BC17` | 基线 246 passed / 0 failed |
| cargo-test-final.log | `4503854A128DE8E1…D210` | 补丁后 249 passed / 0 failed |
| cargo-test-red-handle.log | `A445793958EF465F…E1EB` | 改坏看红：1 failed（handle 0 未抓） |
