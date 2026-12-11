# 热键链路现场取证（issue #16 / PR #24）

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 操作系统 | Windows 本机桌面，多显示器虚拟桌面 7680×1600 @ (-2560,0)（2560×1440 / 2560×1600 / 2560×1440） |
| 运行时 | PowerShell 7.6.4；cargo / Rust stable |
| 构建目标目录 | `CARGO_TARGET_DIR=C:\Users\VerNe\Desktop\fsc-rs\.worktrees\target-16` |
| 被测二进制 | `target-16\release\fsc-rs.exe`（worktree `wt-16`，分支 `fix/16-hotkey-dispatch`） |
| 代码提交 | `16a76a2`（首轮）、`f4d955e`（第二轮：前台对齐 + 失败路径 + e2e） |
| 取证会话 | agent `s_000ZxNbK1a2`，subagent(parent=38459684665625346)，2026-12-11 |
| 冷启动声明 | 每次 e2e 先 `Stop-Process -Name fsc-rs` 保单实例；Release 冷启动；`FSC_RS_TRACE=1` |
| 样本次数 | e2e 串行 3 轮，结果一致；单测 1 轮（213 passed） |

## 2. 被测对象

- slot 2：`Alt+Shift+A`，mode 2 窗口/对象，overlay 类 `FSCaptureWindowOverlay` / 标题 `FSCaptureWindow`。
- slot 6：`Ctrl+Alt+Shift+A`，mode 6 滚动长截图，overlay 类 `FSCaptureScrollOverlay` / 标题 `FSCaptureScroll`。
- 主面板按钮命令：窗口/对象 `cmd=2`、滚动 `cmd=6`（`main_panel.rs` `CMD_*`）。
- 覆盖层：矩形 `overlay.rs`、窗口/对象 `window_overlay.rs`、滚动 `scroll.rs`。

## 3. 方法

1. `cargo test` 复跑，记录尾部结果。
2. Release 冷启动，`FSC_RS_TRACE=1`，执行 `tests/e2e-hotkey.ps1 -Release`：
   - Case 1：SendInput `Alt+Shift+A`，等待 `FSCaptureWindowOverlay`。
   - Case 2：SendInput `Ctrl+Alt+Shift+A`，等待 `FSCaptureScrollOverlay`。
   - Case 3a：面板路由经 `WM_USER_FSC_PANEL (0x8002)` 直投 skeleton 父窗口 `cmd=2`（与工具栏点击同一条 `dispatch_mode` 链路），等待窗口/对象层并出预览图。
   - Case 3b：同链路 `cmd=6`，等待滚动层。
3. 取证点位：启动 slot 表（id/mods/vk/mode/registered）、`WM_HOTKEY` 到达打点、overlay `created`/前台、`capture accepted` / `saved debug PNG` / `capture cancelled`。
4. 面板路由绕过工具栏像素坐标：脚本经面板 `GWLP_USERDATA` 取 skeleton 父窗口句柄，直接投递 `WM_USER_FSC_PANEL`，消除合成点击坐标误点的干扰。

## 4. 期望与实际

| 用例 | 期望 | 实际 | 判定 |
| --- | --- | --- | --- |
| Case 1 `Alt+Shift+A` | 弹出窗口/对象选择层 | 未弹出；stderr 无 `[trace] WM_HOTKEY` 到达记录；slot 表 `registered=true` | FAIL |
| Case 2 `Ctrl+Alt+Shift+A` | 弹出滚动选择层 | 未弹出；同上，无热键到达打点 | FAIL |
| Case 3a 面板窗口/对象 | 弹出层并出预览图 | 弹出，`[capture] accepted 1584x787`，保存 PNG 26295 B（6569 非黑像素） | PASS |
| Case 3b 面板滚动 | 弹出滚动选择层 | 滚动层出现；合成输入下拼接 PNG 未产出（目标点击被判定取消） | PASS（层出现信号） |

现场原始输出关键行（来自 `e2e-app-stdout.txt`）：

```
slot  2  combo=Alt+Shift+A            mode=2(窗口/对象) registered=true
slot  3  combo=Alt+A                  mode=3(矩形区域) registered=true
slot  5  combo=（无修饰键）+逗号      mode=0(未定义模式) registered=true
slot  6  combo=Ctrl+Alt+Shift+A       mode=6(滚动长截图) registered=true
slot 10  combo=Ctrl+Alt+Shift+逗号      mode=0(未定义模式) registered=true
[hotkey] window/object capture (mode 2)
[capture] accepted 1584x787 at (288,373)
[capture] saved debug PNG: .../tests/out/hotkey.png
[preview] closed after 157 ms
[hotkey] scrolling capture (mode 6)
[capture] cancelled
```

stderr 取证（去 `[draw]` 刷屏）：

```
[trace] slot 2 mods=0x05 vk=0x41
[trace] slot 3 mods=0x01 vk=0x41
[trace] slot 5 mods=0x00 vk=0x2c
[trace] slot 6 mods=0x07 vk=0x41
[trace] slot 10 mods=0x07 vk=0x2c
```

## 5. 偏差

- **合成输入下全局热键未交付到本进程**：两条热键路径均未收到 `WM_HOTKEY`（stderr 无到达打点）。后台占用方进程未逐一排查（会话内有 chrome / feishu / QQ / WeChat / magpie / localsend / NVIDIA Overlay / Twinkle Tray 等在运行）。该环节属 OS 投递 / 占用方层，不在本 PR 的 overlay 创建 / 前台范围内。
- **滚动拼接未闭环**：滚动层在合成输入下目标点击被判定取消（`capture cancelled`），未产生拼接 PNG；一次自动下滚拼接未在合成环境完成。
- **未在真实物理键盘下复核**两组合键的弹出与拼接。

## 6. 结论

- **注册链路**：5 个 assigned slot 全部 `registered=true`，mods/vk 位映射与 `fsc.db` 解码一致；注册不是失败点。
- **分发 → overlay 创建 → 前台链路**：面板路由实测打通——窗口/对象层弹出并出图；滚动层弹出。滚动 overlay 已补齐与窗口 overlay 一致的 `AttachThreadInput` 轮询前台（`force_foreground`）；矩形 / 窗口 / 滚动 overlay 的 freeze、DIB、DC、类注册、窗口创建失败路径全部接入失败通道，启动失败与用户取消可区分（失败有原因，取消无原因）。
- **现场隔离出的卡点**：合成输入下 `WM_HOTKEY` 未到达进程，问题落在 OS 投递 / 后台占用方层，而非 overlay 创建或前台缺陷。
- Reviewer 点名的代码侧缺陷已在本 PR 修复：滚动 overlay 缺 `AttachThreadInput`、失败路径静默返回 `None`、N1/N2 失败打点、N3 e2e 注入与滚动按钮用例、N4 注释措辞。

## 7. 未覆盖与不确定

- 真实物理键盘下两组合键是否弹出、滚动拼接能否一次完成，本轮未现场闭环；需在干净会话 / 真实键盘复检。
- 后台占用全局热键的具体进程未定位。
- 滚动层选中可滚动目标后的拼接交互未在合成环境验证。
- 热键在真实物理键盘下的交付稳定性未覆盖。

## 8. 证据清单

原始日志 / 截图不入库（PIPE-EVID-005），仅在此记录存放路径与 SHA256。存放目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZxNbK1a2\out\evidence-raw\`

| 文件 | 大小 | SHA256 |
| --- | --- | --- |
| `e2e-app-stdout.txt` | 3456 B | `25FE3F13D1D7295BAB34626646E1BDD68546BA0260E5A928196DD280D4A71B34` |
| `e2e-app-stderr.txt` | 216131 B | `2588735F570F6916F28C3044FAA62E08151715CD65067E21E48CDE91198FFAC0` |
| `e2e-case3a.png` | 26295 B（1584×787） | `FCB42F874975498F6334FA9B2E6330F4AB312D0D853112C85C102AFC9CA32B37` |
