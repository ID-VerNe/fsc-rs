# #14 图标尺寸设置 — 独立 Verifier 回签（PR #19）

对应 issue #14、PR #19。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`；门禁 `cargo test` |
| 显示 | 三屏虚拟桌面；系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 每组实测前结束残留 `fsc-rs` 进程，单实例；结束关进程不留窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，取证前 `IconSize=1`（Medium），未改动 |

## 2. 被测对象

- `src/config/settings.rs`：`IconSize{Small=0, Medium=1, Large=2, XL=3}`，`pixels()` = 16/20/24/32；`from_i8/as_i8` 解码；`IconSize` Int8 字段持久化。
- `src/main_panel.rs`：`panel_metrics(icon)` 按档位派生面板宽/高、按钮边长、图标边长；`btn = icon + 7`；面板宽度按可见按钮列数重算。
- `src/editor/host.rs`：Draw 页 rail/动作列图标随 `IconSize` 档位（页面线程启动时捕获档位）。
- 单测：Small 复现基线 309×60 / 23 px 按钮 / 16 px 图标；四档下按钮不越界、互不重叠；档位升高面板宽/高单调不减；图标边长 ≤ 按钮边长。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 冷启动 release，枚举窗口确认主面板/Draw 页存在。
3. 源码走读：核对四档尺寸派生、不重叠/不越界单测、`IconSize` 持久化往返。
4. 复现路径按 issue：Options → Icon Size 四档，截图对比主面板/左轨图标大小，确认不重叠/不裁切；重启确认持久化。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`（含 `default_tier_matches_baseline_geometry`、四档不重叠/不越界/单调增长用例）。
`cargo build --release`：退出码 0，59.79s，36 条基线风格告警。

### 4.2 实机可达性

- 冷启动主面板 `FSCaptureMainPanel` 可见；Draw 页按设计隐藏。本会话未到达可交互的托盘 Options 菜单与 Draw 左轨，四档图标的实际大小、并排间距、是否裁切未目视核对。
- 未实测：四档切换后主面板/预览工具栏/Draw 左轨图标同步缩放；重启后档位保持。

### 4.3 源码核对

- 旧问题：按钮内图标固定 16×16，无设置项、无档位派生。
- 修复后：档位 → `pixels()` → 面板/按钮/图标尺寸一条派生链；纯几何函数可单测，覆盖重叠、越界、单调、图标≤按钮；`IconSize` 写入 `fsc.db` Int8，启动解码回档位。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话，四档切换未执行，无样本）。
- 图标清晰度/锯齿在高分屏下的表现属目视项；源码层尺寸派生与不重叠/不越界已由单测覆盖，真机视觉效果需复测。

## 6. 结论

**未通过** — 本 agent 会话未能在真机复测，待物理交互回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 源码层：四档尺寸派生、面板重算、不重叠/不越界/单调增长与 `IconSize` 持久化均已落地并有单测；但 issue 验收要求的「切换后主面板/预览/Draw 同步变化并持久化」「16/24/32 档无重叠、无裁切、无文本溢出」「高 DPI 清晰不锯齿」未在真机确认。
- 建议：保留 `st/verify-pending` + `needs-live-verify`；在可交互环境逐档切换截图对比，并重启验证档位保持。

## 7. 未覆盖与不确定

- 未实测预览工具栏文本按钮在各档的排版（本轮预览为文本按钮，无独立图标尺寸档）。
- 未实测 125%/150% DPI 下图标清晰度与锯齿。
- Draw 左轨 17 行在最大档下是否仍完整未目视。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/槽位日志 |
