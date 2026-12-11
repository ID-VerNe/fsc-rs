# #16 热键链路（窗口/滚动捕获）— 独立 Verifier 回签（PR #24）

对应 issue #16、PR #24。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证。遗留复检由 issue #30 跟踪。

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

- `src/shell.rs`：`mode_for_slot` 槽位→模式映射；启动注册热键并在 stdout 打印每槽 `(combo, mode, registered)`；`dispatch_mode` 按模式分派窗口/矩形/滚动捕获。
- `src/main_panel.rs`：主面板「窗口/对象」(cmd=2)、「滚动窗口」(cmd=6) 项 `enabled: true`，点击走同一 `run_panel_command → dispatch_mode`。
- `src/capture/window_overlay.rs`、`src/capture/scroll.rs`：窗口/滚动覆盖层实现。
- 遗留：真实 `WM_HOTKEY` 投递、滚动自动下滚拼接、热键冲突/overlay 失败可见提示。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 实机冷启动 release，读热键槽位注册日志；经骨架窗口直投面板命令 cmd=2（窗口/对象）、cmd=6（滚动），枚举覆盖层窗口类名/标题/矩形并核对日志。
3. 合成输入尝试：`keybd_event` 发送 `Alt+A`（等价 issue 候选的 SendInput 路径），观察是否投递 `WM_HOTKEY`、是否弹出覆盖层。
4. 复现路径按 issue：`Alt+Shift+A` 开窗口/对象选择层；`Ctrl+Alt+Shift+A` 开滚动选择层并自动下滚拼接；主面板按钮与快捷键行为一致。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`（含 `slot_mode_mapping_matches_spec_04`、`mode_label_is_nonempty_for_known_modes`、`conflict_report_lists_combo_mode_and_suggestion`）。
`cargo build --release`：退出码 0，59.79s，36 条基线风格告警。

### 4.2 实机已验证项（面板按钮路径）

- 热键槽位注册日志（verify-out.txt）：slot 2 `Alt+Shift+A` mode=2 注册=true；slot 3 `Alt+A` mode=3 注册=true；slot 6 `Ctrl+Alt+Shift+A` mode=6 注册=true；未定义模式槽位 mode=0。
- 面板命令 cmd=2 投递后：`FSCaptureWindowOverlay`（标题 `FSCaptureWindow`）覆盖层打开，主面板隐藏；日志 `[hotkey] window/object capture (mode 2)`（hk16-out.txt）。
- 面板命令 cmd=6 投递后：`FSCaptureScrollOverlay`（标题 `FSCaptureScroll`）覆盖层打开；日志 `[hotkey] scrolling capture (mode 6)`（hk16b-out.txt）。
- 即：面板按钮 → 分派 → 窗口/滚动覆盖层创建这条链路在真机可达；窗口/滚动按钮在源码中 `enabled: true`。

### 4.3 未验证项（本会话受限，不可由 agent 回签）

- **真实热键路径未验证**：合成 `keybd_event` `Alt+A` 未触发 `WM_HOTKEY`——无覆盖层窗口、无对应日志行；与已知结论一致：合成输入不投递全局热键。`Alt+Shift+A` / `Ctrl+Alt+Shift+A` 的真实 `WM_HOTKEY` 触发链路必须由物理键盘在真机复测，agent 会话无法模拟物理按键。
- **滚动自动拼接未验证**：滚动覆盖层虽可创建，但「自动下滚拼接」在本会话未执行；目标窗口可滚动性、覆盖层持续前台、拼接结果均未实测。
- **失败可见性未验证**：热键冲突 / overlay 创建失败是否有可见提示（不再静默无反应）未在真机核对。
- 主面板按钮与快捷键行为一致性：按钮路径已打通；快捷键路径受上条阻断，未能比对。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话；真实热键未触发、滚动拼接未执行，无样本）。
- 覆盖层创建以窗口类名/标题/矩形枚举 + 日志行双重记录；热键投递与拼接质量属物理交互项，不能以面板消息路径替代。

## 6. 结论

**不可验证** — 物理键盘路径 agent 无法回签，保留 open，跟踪 #30。

- 门禁：220 passed / 0 failed；release 构建成功。
- 已验：槽位注册日志正确；面板按钮路径可打开窗口/对象与滚动覆盖层，分派日志落地。
- 不可验：真实 `WM_HOTKEY` 触发（`Alt+Shift+A`、`Ctrl+Alt+Shift+A`）、滚动自动下滚拼接结果、冲突/失败可见提示、按钮与快捷键行为一致性。
- 处置：保留 `st/verify-pending` + `needs-live-verify`，不自行关闭；本 issue 遗留复检由 **#30**（物理键盘下窗口/滚动热键弹出与滚动拼接复检）跟踪。建议在具备物理键盘的真机上按 issue 两条热键 + 一轮滚动拼接复测。

## 7. 未覆盖与不确定

- 未测浏览器/资源管理器前台时窗口捕获的焦点获取（`SetForegroundWindow`/`AttachThreadInput` 顺序）。
- 未测滚动捕获在长页面上的拼接段数与最终图像尺寸。
- 未测多热键冲突时的非阻塞提示文案与建议替代键。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| hk16-out.txt | `3ADA79F9A07FEA51…3994` | 窗口/对象覆盖层 + `mode 2` 日志 |
| hk16b-out.txt | `9961B2879B730E80…2C27` | 滚动覆盖层 + `mode 6` 日志 |
| verify-out.txt | `AFD81B2C5094745F…8175` | 热键槽位注册日志 |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
