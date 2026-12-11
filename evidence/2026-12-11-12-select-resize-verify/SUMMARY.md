# #12 选中/移动/缩放链路 — 独立 Verifier 回签（PR #25）

对应 issue #12、PR #25。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`；门禁 `cargo test` |
| 显示 | 三屏虚拟桌面；系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 每组实测前结束残留 `fsc-rs` 进程，单实例；结束关进程不留窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，未改动 |

## 2. 被测对象

- `src/editor/host_ui.rs`：按下帧取 `press_origin()`（缺失时回退 `interact_pointer_pos()`），先判 `canvas_rect.contains`，再交 `board.on_pointer_down`；拖拽/抬起走 `on_pointer_drag/on_pointer_up`（host_ui.rs:1116-1167）。
- `src/editor/board.rs`：
  - 手柄命中优先于对象命中（`handle_at` → `State::Resizing`）；对象命中 `select_at` → `State::Dragging`；空白 → `RubberBand`（board.rs:2098-2225）。
  - `Dragging` 移动 `move_selection`；`Resizing` 走 `resize_selection`；拖拽首帧越过阈值才补 undo 检查点（board.rs:2231-2336）。
  - 选中框 + 8 个手柄在 `host.rs:585-611` 按屏幕空间绘制（常量尺寸，不随 zoom 缩放）。
  - 单测：拖拽平移后 undo 还原、右下角手柄缩放后 undo 还原、纯点击不产生 undo 项、Ctrl/Shift 扩展选择、空白点击清选择进 rubber band。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 冷启动 release，枚举窗口确认 Draw 页存在且按设计隐藏。
3. 源码走读：核对「按下与拖拽开始分离」、手柄/对象命中优先级、移动/缩放/撤销检查点。
4. 复现路径按 issue：矩形工具画矩形 → 切 Select → 点内部选中 → 拖动 (+50,+30) 断言位移 → 拖右下角缩放 → Ctrl+Z 逐步回退；125% DPI 下复查命中。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`。`cargo build --release`：退出码 0，59.79s，36 条基线风格告警。

### 4.2 实机可达性

- Draw 页窗口类 `Window Class`、标题 `绘制`，按设计隐藏；本会话 agent 无法在前台桌面完成真实绘制/点击/拖拽，未到达可交互画布。
- 未能实测：单击对象内部选中是否出现选中框与 9 点；拖动对象是否位移 (+50,+30)；拖右下角手柄是否缩放；松开后位置/尺寸是否保持；Ctrl+Z 是否逐步回退。

### 4.3 源码核对

- 旧问题：画布只申请 `Sense::drag()`，纯点击不进 `on_pointer_down`；`drag_started()` 已过阈值，`local` 取当前位置而非按下位置，稍动即离开 5 px 手柄容差，落到 rubber band/select。
- 修复后：`press_origin()` 在按下帧记录起点做命中；手柄命中先判；拖拽首帧才记 undo 检查点；纯点击不留下撤销项（单测 `plain_click_replaces_selection` 等覆盖）。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话，画布操作未执行，无样本）。
- 位移/缩放数值（+50,+30、bbox 变化）需真机拖拽测量；源码层命中/状态机/undo 链路已落地并有单测，但不替代真机复测（PIPE-MERGE-004）。

## 6. 结论

**未通过** — 本 agent 会话未能在真机复测，待物理交互回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 源码层：选中/拖拽/手柄缩放/undo 检查点链路已落地，单测覆盖平移、缩放、撤销还原、纯点击无残留 undo；但 issue 验收要求的「单击内部可选中并出现选中框与手柄」「拖动移动 / 8 手柄缩放后保持」「独立 undo 检查点、Ctrl+Z 逐步回退」「125%/150% DPI、Fit/100% 命中不偏移」需真机复测。
- 建议：保留 `st/verify-pending` + `needs-live-verify`，在可交互环境按 issue 步骤画矩形→选中→拖 (+50,+30)→拖角点→Ctrl+Z 逐步回退，并在 125% DPI 复跑命中。

## 7. 未覆盖与不确定

- 未实测对象拖动后的实际像素位移与 bbox 还原。
- 未实测 8 个手柄（含中心/对象区域）的缩放作用方向与数值。
- 未实测方向键微移、Delete 删除、125%/150% DPI 命中。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/槽位日志 |
