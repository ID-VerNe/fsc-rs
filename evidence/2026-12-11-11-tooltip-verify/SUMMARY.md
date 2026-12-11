# #11 Draw 图标 tooltip 定位/遮挡 — 独立 Verifier 回签（PR #23）

对应 issue #11、PR #23。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`；门禁 `cargo test` |
| 显示 | 三屏虚拟桌面；系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 每组实测前结束残留 `fsc-rs` 进程，单实例；结束关进程不留窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，取证前字段已记录、未改动 |

## 2. 被测对象

- `src/editor/host_ui.rs`：
  - `tooltip_placement(icon, screen, tip_w, tip_h)`：默认显示在图标上方，顶部无空间时翻转到下方，水平方向在屏幕左右边界内 clamp（host_ui.rs:376-413）。
  - `icon_tooltip(ui, resp, text, icon)`：按 `tooltip_placement` 结果用 `egui::Tooltip` 固定 rect 弹出（host_ui.rs:424-447）。
  - 单元测试覆盖：上方定位、顶部无空间翻下、左右边界 clamp、两行换行高度、tooltip 不覆盖指针热点（host_ui.rs:2988-3061）。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 冷启动 release，枚举窗口类名/标题/可见性，确认 Draw 页窗口存在且按设计隐藏。
3. 源码走读：核对 tooltip 锚点方向、边缘翻转、水平 clamp、热点避让与长文本换行。
4. 复现路径按 issue：`Alt+A` 截图 → `D` 打开 Draw → 悬停左轨任意图标；再悬停底部一行图标 / OK·Cancel。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`（cargo-test.log）。
`cargo build --release`：退出码 0，`Finished release profile [optimized] target(s) in 59.79s`，36 条基线风格告警。

### 4.2 实机可达性

- 冷启动 Draw 页窗口类 `Window Class`、标题 `绘制`，按设计隐藏；本会话 agent 无法在前台桌面完成真实鼠标悬停，未能拉起可交互的 Draw 左轨/动作列做目视核对。
- 未能实测：tooltip 是否在图标上方、是否压住指针热点；底部边缘图标 / OK·Cancel 悬停时是否换向、是否被截断。

### 4.3 源码核对

- 旧问题：`on_hover_text(tip)` 走 egui 默认指针附近锚点，未指定方向；左轨 60 px 宽，长提示向下弹出易盖住鼠标热点。
- 修复后：统一 `icon_tooltip` 固定 rect 方案，上方优先、贴顶翻转下方、水平 clamp；热点避让在单测中按 4×4 热点矩形与 tooltip 矩形不相交断言。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话，悬停未执行，无样本）。
- tooltip 位置/遮挡属目视 + 命中几何判断，源码层与单测已覆盖几何关系，但 issue 验收要求的「不覆盖鼠标热点」「上下边缘自动换向且完整可见」「长文本不截断」需真机悬停复测。

## 6. 结论

**未通过** — 本 agent 会话未能在真机复测，待物理交互回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 源码层：tooltip 定位/翻转/clamp/热点避让/换行均已落地并有单测；但左轨图标、动作列、底部 OK/Cancel 的实际弹出位置与遮挡情况未在真机目视确认。
- 建议：保留 `st/verify-pending` + `needs-live-verify`，在可交互环境按 issue 步骤逐图标悬停复测（含贴顶/贴底边缘换向）。

## 7. 未覆盖与不确定

- 未实测 tooltip 相对图标的实际上下方位与像素间距。
- 未实测贴底一行图标 / OK·Cancel 悬停时 tooltip 是否越窗截断。
- 长文本换行后的实际高度与可读性未目视。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/槽位日志 |
