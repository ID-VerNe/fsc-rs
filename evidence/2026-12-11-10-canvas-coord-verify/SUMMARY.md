# #10 Draw 画布坐标偏移 — 独立 Verifier 回签（PR #18）

对应 issue #10、PR #18。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证；实现侧证据见 `evidence/2026-12-11-13-i18n/` 与实现者台账行。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`（`target\release\fsc-rs.exe`）；门禁 `cargo test`（debug） |
| 显示 | 三屏虚拟桌面；系统 DPI 96（100%）；本机 UI LCID 0x0804（zh-CN） |
| 冷启动 | 每组实测前 `Get-Process fsc-rs | Stop-Process -Force`，保证单实例；结束后关进程，桌面不留窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`（取证前 `LanguageNo=2`、`IconSize=1` 已记录，未改动） |

## 2. 被测对象

- `src/editor/host_ui.rs`：画布布局与指针入口。
  - `set_canvas_layout(off, pixels_per_point())` 在同一处记录原点与像素比（host_ui.rs:1087）。
  - 交互区 `allocate_exact_size(rect.size(), Sense::click_and_drag())`，`canvas_rect` 为唯一命中/绘制矩形（host_ui.rs:1097）。
  - 按下取 `press_origin()`、命中判断 `canvas_rect.contains(p)`；拖拽/抬起取 `interact_pointer_pos()`，局部坐标统一 `local = p - canvas_rect.min`（host_ui.rs:1116-1150）。
- `src/editor/board.rs`：命中、选择、拖拽、缩放、撤销状态机。
- 门禁：`cargo test` 全量回归；`cargo build --release`。

## 3. 方法

1. 门禁：干净工作区 `cargo build --release`，原始 stdout 留存出仓；`cargo test` 记录通过/失败数。
2. 实机冷启动 release 二进制，枚举进程窗口类名/标题/可见性/矩形；经骨架窗口投递面板命令观察覆盖层与面板显隐。
3. 源码走读：对照 issue「证据链」列的旧坐标口径（viewport 坐标、absolute rect、未统一原点/DPI）核对修复后的换算路径。
4. 复现命令按 issue `## 现象`：`Start-Process .\target\release\fsc-rs.exe`，路径 `Alt+A` → 预览按 `D` → 最大化 Draw → 矩形/线条拖拽对比指针起点与图形起点；Select 点已有对象对比点击位置与选中框。

## 4. 期望与实际

### 4.1 门禁（PIPE-PR-009）

命令：`cargo test`
结论行：

```
test result: ok. 220 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.67s
```

命令：`cargo build --release`
结论行：

```
warning: `fsc-rs` (bin "fsc-rs") generated 36 warnings
Finished `release` profile [optimized] target(s) in 59.79s
```

36 条 warning 为基线既有风格告警（non_snake_case / dead-code），无错误级告警；release 构建退出码 0。

### 4.2 实机可达性

- 冷启动后主面板 `FSCaptureMainPanel`（标题 `FastStone Capture`）可见；Draw 页窗口类 `Window Class`、标题 `绘制`，隐藏；骨架窗口隐藏。
- 经骨架投递矩形捕获命令（cmd=3），`FSCaptureRectOverlay` 覆盖层打开、主面板隐藏；取消后主面板恢复（详见 #15 证据）。
- **未能到达可交互的 Draw 画布**：本会话 agent 无法在前台桌面上完成真实鼠标拖拽（覆盖层被前台 Chrome/WorkBuddy 窗口遮挡；外部 `ShowWindow` 拉起的隐藏 Draw 页被 eframe 下一帧重新隐藏），因此 issue 要求的「指针起点 vs 图形起点」「点击位置 vs 选中框」像素级偏差无法在本会话实测。

### 4.3 源码核对（对照 issue 旧证据链）

- 旧问题：面板布局直接用 `viewport_rect()`、画布交互区用 absolute rect、`interact_pointer_pos()` 只做 `local = p - rect.min`，未统一 viewport 原点 / client 原点 / DPI·points 换算。
- 修复后：绘制与命中共用同一 `canvas_rect` 与同一 `image_layout` 原点（host_ui.rs:1086-1097、host.rs:547-557）；入口一次完成 screen→local 换算；`pixels_per_point` 随布局记录进 `board`。坐标口径在源码层已收敛到单一基准。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话，画布拖拽/点击未执行，无样本）。
- 源码层未发现二次原点重算或两套命中矩形；但 ≤1 px 级偏差必须在真机物理交互下复测，不能以源码走读或单测替代（PIPE-MERGE-004）。

## 6. 结论

**未通过** — 本 agent 会话未能在真机复测，待物理交互回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 源码层：坐标基准已收敛到共享 `canvas_rect`，旧的 viewport/absolute 双原点口径已消除；但 issue 验收要求的「最大化/全屏、100%/Fit、125%/150% DPI 下鼠标与落点误差 ≤1 px」「Select 命中位置与视觉一致」均需在真实 Draw 画布上多点位复测，本会话不具备该条件。
- 建议：保留 `st/verify-pending` + `needs-live-verify`，由具备前台鼠标/键盘交互条件的环境按 issue 步骤复测（≥3 个点位 + 125% DPI/zoom≠100% 复跑）。

## 7. 未覆盖与不确定

- 未实测最大化/全屏后画布落点偏差；未实测 125%/150% DPI 与 zoom≠100% 下的命中。
- 未实测 Select 工具点击已有对象的选中框/手柄命中位置。
- 坐标换算的单测（viewport 原点非零、ppi=1.25/1.5、画布 rect 偏移互逆）在 `cargo test` 中通过，但不替代真机像素复测。

## 8. 证据清单

原始日志/截图不入库（PIPE-EVID-005）。外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论（Finishing 59.79s） |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/热键槽位日志 |
