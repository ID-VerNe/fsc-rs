# #15 捕获/预览/Draw 显隐与置顶联动 — 独立 Verifier 回签（PR #20）

对应 issue #15、PR #20。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`；门禁 `cargo test` |
| 显示 | 三屏虚拟桌面；系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 每组实测前结束残留 `fsc-rs` 进程，单实例；结束关进程不留窗口、无孤儿窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，未改动 |

## 2. 被测对象

- `src/winvis.rs`：显隐状态机纯逻辑，事件 `CaptureStart / CaptureAccepted / CaptureCancelled / DrawRequested / DrawAccepted / DrawCancelled / PreviewClosed`；动作 = 隐藏/显示/置顶各浮动窗。
- `src/shell.rs`：命令前后按状态机 `apply_actions` 隐藏/恢复主面板；捕获完成 `open_preview` 显示并置顶预览；`poll_draw` 处理 Draw 往返。
- `src/preview.rs`：`open_draw` → DrawRequested（显示+置顶 Draw、隐藏预览）；`poll_draw` 处理 Accepted/Cancelled（隐藏 Draw、恢复并置顶预览、刷新图像）。
- 单测：rule1 开始捕获隐藏浮动窗；rule1b 取消恢复进入前可见性；rule2 完成后显示并置顶预览；rule3 D 后 Draw 置顶、预览隐藏；rule4 OK 后隐藏 Draw、恢复预览置顶；rule5 Cancel 隐藏 Draw、恢复预览原图；rule6 关闭预览恢复主面板、不留孤儿 Draw；两轮完整往返状态正确无孤儿。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 实机冷启动 release，枚举窗口类名/标题/可见性/矩形；投递面板命令观察覆盖层开合与主面板显隐；取消后复查主面板恢复。
3. 源码走读：核对状态机事件在 shell/preview 两侧的接线与置顶调用。
4. 复现路径按 issue：截图→预览置顶；D→Draw 在前、预览隐藏；Ctrl+S→Draw 隐藏、预览回来显示更新图；Alt+A 期间主面板/预览不挡选区；取消恢复；连续两轮无孤儿。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`（winvis 规则 1–6 + 两轮往返无孤儿用例全绿）。
`cargo build --release`：退出码 0，59.79s，36 条基线风格告警。

### 4.2 实机已验证项

- 冷启动：主面板可见，Draw 页隐藏，骨架隐藏。
- 投递矩形捕获命令（cmd=3）后：`FSCaptureRectOverlay` 覆盖层打开，主面板隐藏（CaptureStart 动作）；日志 `[hotkey] rectangle capture (mode 3)`。
- 取消捕获后：日志 `[capture] cancelled`，主面板恢复可见（CaptureCancelled 恢复进入前可见性）。

### 4.3 实机未覆盖项（本会话受限）

- 未到达「捕获完成 → 预览置顶」「D → Draw 置顶/预览隐藏」「Ctrl+S/OK → Draw 隐藏/预览回显更新图」「Cancel → 预览回显原图」的完整 Draw↔Preview 往返；这些阶段在本会话被前台遮挡与 Draw 页外部重隐藏阻断。
- 未实测：Alt+A 选区期间主面板/预览是否遮挡选区；连续两轮后是否无孤儿窗口（单测 `two_full_round_trips_leave_correct_state_without_orphan` 覆盖两轮往返无孤儿）。

### 4.4 源码核对

- 旧问题：面板命令前后只 `ShowWindow(SW_HIDE/SW_SHOW)`，未处理已存在的预览/Draw；`open_draw` 不隐藏预览、不置顶 Draw；`poll_draw` 不恢复预览置顶。
- 修复后：事件集中到 `winvis` 状态机；shell/preview 两侧按事件发动作；DrawRequested 隐藏预览并置顶 Draw，Accepted/Cancelled 隐藏 Draw、恢复并置顶预览；PreviewClosed 恢复主面板且不留下孤儿 Draw。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话；完整往返未执行，无样本）。
- 置顶/前后台顺序属窗口层级实测项；状态机纯逻辑已单测，但真机窗口层级与「预览回显更新图」需在可交互环境复测。

## 6. 结论

**未通过** — 两段转换 live 已验，完整 Draw↔Preview 往返待真机回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 已验：CaptureStart 隐藏主面板、CaptureCancelled 恢复主面板；状态机规则 1–6 与两轮往返无孤儿单测全绿。
- 未验：捕获后预览主动置顶；D 后 Draw 置顶且预览隐藏；OK/Cancel 后 Draw 隐藏、预览回显（更新图/原图）；选区期间不遮挡；连续两轮无孤儿窗口。
- 建议：保留 `st/verify-pending` + `needs-live-verify`；在可交互环境按 issue 步骤跑两轮完整「截图→预览→D→Draw→保存/取消」往返，核对前后台顺序与回显图像。

## 7. 未覆盖与不确定

- 未实测预览窗口在捕获完成后的实际置顶层级（是否被其他窗口盖住）。
- 未实测 Draw 保存回预览后图像是否为更新后版本。
- 多标签/多预览页的显隐顺序本轮未涉及（属已知范围外）。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| smoke2-out.txt | `AF30596ABCF721CD…D757` | 矩形捕获打开 + `[capture] cancelled` 恢复日志 |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/槽位日志 |
