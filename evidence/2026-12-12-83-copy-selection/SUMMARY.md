# #83 Copy 场景选区注入修复摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（三屏 + 150% DPI；PowerShell 5.1 跑 E2E；cargo / rustc 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；release 共享 `target` 目录；本 PR 仅改 E2E harness 脚本与验收手册，未改产品源码 |

## 2. 被测对象

- 基线 commit：`ead1c99891e8ef8b3ebe8dc1f3e9a75de0361ad5`（origin/master，PR #87 合并；PR #89 证据已并入新 master `e4597f6`，与本 PR 改动文件不重叠）。
- 分支 / worktree：`test/83-e2e-selection` / `.worktrees/wt-83`。
- 对应 issue：#83（Refs #52 #79）。
- 被测 release exe：`target\release\fsc-rs.exe`，9,894,400 B，SHA256 `EF8098560D77BDE458F90F11AC918E3FB56CB544BAB466DA20B057A6B169B909`；PE 头 `Subsystem=2 (Windows GUI)`。

## 3. 问题与修法

### 3.1 问题（根因定位）

第二轮独立复跑 Copy 3 轮 = 2 PASS / 1 FAIL。失败轮截图中黄色虚线选区框已出现，说明选区登记成立；残留短板在 **Ctrl+C 送达通道**：`SendCtrlKey` 原先在单次 `SetForegroundWindow` + 160ms 后用 `keybd_event` 物理注入，按键路由到「当时的前台窗口」。失败轮豆包订阅/额度面板压在最前、fsc-rs 预览在后台，Ctrl+C 落到别的应用，预览窗未收到 `WM_KEYDOWN`，`copy_selection` 未触发。产品侧 `ctrl = GetKeyState(VK_CONTROL)` 异步判定，纯补 'C' 消息不够。

### 3.2 修法（选区消息直送 + Ctrl+C 前台保证 + 重试）

**选区拖拽（鼠标通道）**：
- `PostMessage` 直接向预览 hwnd 投递鼠标消息，不经过物理光标：
  - `WM_LBUTTONDOWN (0x0201)`：wParam = `MK_LBUTTON (0x0001)`，lParam 打包客户区起点；
  - 沿拖拽路径分步 `WM_MOUSEMOVE (0x0200)`，wParam 仍带 `MK_LBUTTON`；
  - `WM_LBUTTONUP (0x0202)`：wParam = 0，lParam 打包客户区终点。
  - 客户区坐标由 `GetClientRect` 取得；lParam 按 `((y & 0xFFFF) << 16) | (x & 0xFFFF)` 打包，与产品 `preview.rs` 解包口径一致。
- 落点比例：顶部预留工具栏带 `TOOLBAR_H=98`、底部预留标签条+状态栏 `TAB_H=22 + STATUS_H=20 = 42`；横向取客户区 30%–70%，纵向取客户区中线 ±10%（位图垂直居中，中线恒在位图内）。

**Ctrl+C 送达（键盘通道）**：
- 发键前先做前台保证：`AttachThreadInput` 挂到当前前台线程 → `SetForegroundWindow(preview)` → 轮询最多 ~1s 直到 `GetForegroundWindow()==preview`。
- 1s 内拿不到前台：**不盲发** Ctrl+C，记一条 `copy.foreground-failed` FAIL（明细写明「环境抢占，非产品缺陷」并带抢占窗口 title / class），随后重试整轮一次。
- 前台确认后仍用 `keybd_event` 发 Ctrl 键序（产品 `GetKeyState(VK_CONTROL)` 需要物理键态成立）；未改纯 `PostMessage` 补 'C' 路线。
- **断言口径未放宽**：`copy.preview-closed` 仍为 `-not IsWindowVisible`，`copy.clipboard-image` 仍为 `HasClipboardImage()`；`copy.noselection.*` 两条断言逐行未变。

### 3.3 EOL 归一

- `tests/e2e-acceptance.ps1`、`docs/E2E-ACCEPTANCE.md`、证据文件行尾全部归一回 LF；ps1 保留 UTF-8 BOM `EF BB BF`，md 为 UTF-8 无 BOM。避免整文件 LF→CRLF churn 放大 diff。

## 4. 期望与实际（release E2E，exe `EF809856…B909`，同一次构建、同一台机、同一多屏环境）

### 4.1 Copy ×5 连续 PASS

| 轮次 | 报告目录 | 结论行 |
| --- | --- | --- |
| Copy #1 | `tests/out/acceptance/20261212-225427` | `copy.process-alive=PASS copy.preview-closed=PASS copy.clipboard-image=PASS` |
| Copy #2 | `tests/out/acceptance/20261212-225444` | `copy.process-alive=PASS copy.preview-closed=PASS copy.clipboard-image=PASS` |
| Copy #3 | `tests/out/acceptance/20261212-225453` | `copy.process-alive=PASS copy.preview-closed=PASS copy.clipboard-image=PASS` |
| Copy #4 | `tests/out/acceptance/20261212-225508` | `copy.process-alive=PASS copy.preview-closed=PASS copy.clipboard-image=PASS` |
| Copy #5 | `tests/out/acceptance/20261212-225517` | `copy.process-alive=PASS copy.preview-closed=PASS copy.clipboard-image=PASS` |

五轮几何一致：`selection: client (623,464)->(1443,648); client 2066x1055`；拖选前后 visible True/True；截图可见黄色虚线选区框与控制点；五轮均无 `copy.foreground-failed` 记录。

### 4.2 CopyNoSelection ×2

| 轮次 | 报告目录 | 结论行 |
| --- | --- | --- |
| #1 | `tests/out/acceptance/20261212-225541` | `copy.noselection.process-alive=PASS copy.noselection.preview-visible=PASS` |
| #2 | `tests/out/acceptance/20261212-225549` | `copy.noselection.process-alive=PASS copy.noselection.preview-visible=PASS` |

### 4.3 回归：EscapeClose / RoundTrip

- EscapeClose（`20261212-225605`）：`escape.process-alive` / `escape.preview-hidden` / `escape.panel-visible` 全 PASS。
- RoundTrip（`20261212-225613`）：round1 / round2 的 `process-alive` / `preview-restored` / `preview-foreground` / `draw-hidden` 全 PASS；`roundtrip.saved-file` 落盘。

### 4.4 单测 / 静态门禁

- `cargo test --offline --all-targets`：

```
test result: ok. 278 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.64s
```

- `cargo fmt --all -- --check`：exit 0。
- `cargo clippy --all-targets`（`RUSTFLAGS=--cap-lints warn`）：133 条历史 warn（#75），exit 0，无新增告警。
- `scripts/check-assets.ps1 -All`：141 个文件，未发现违规。

## 5. 偏差

- n=1，未外推其它机型 / 分辨率；宽幅截图按宽度适配后位图为横向窄带，纵向落点依赖「位图在客户区垂直居中」的布局假设。
- 鼠标为同进程 `PostMessage` 直送；Ctrl+C 仍经物理 `keybd_event`，但发送前已做前台校验与重试；未实现「拖选后读回选区状态」的探针。
- 三屏捕获 `BitBlt` 重试属产品侧多屏冻结帧健壮性，不在本 harness 单改动面内；release exe 嵌入路径 / 时间戳导致非位级复现，台账哈希定位口径留待后续证据 hygiene 单评估。
- #52 剪贴板 DIB 产品路径仍需在独立 Verifier 全量矩阵中回签；本单只闭环 harness 侧选区登记与按键送达。

## 6. 结论

Copy 选区注入与 Ctrl+C 送达确定性满足 #83 验收：消息直送到位图内客户区坐标，前台确认后再发 Ctrl+C，选区登记后复制选区并关闭预览；无选区 Ctrl+C 保留预览；Esc 与连续两轮路径无回归。申请独立 Verifier 回签，`needs-live-verify` 保持，本单在最终回签通过前不关单。

## 7. 未覆盖与不确定

- 未测多显示器跨屏、高 DPI 缩放下的拖拽落点；未改截图 / 剪贴板裁剪算法。
- 未在 release 实机强制 panic 取证（归 #77/#88 真机回签）。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 六场景 E2E RESULT.md / 进程日志 / 窗口截图 | 见 4.1–4.3 报告目录；原始日志出仓 | 出仓：`.worktrees/wt-83/tests/out/acceptance/20261212-2254*`、`20261212-2255*`、`20261212-2256*` |
| 被测 release exe | SHA256 `EF8098560D77BDE458F90F11AC918E3FB56CB544BAB466DA20B057A6B169B909` | 出仓：`target\release\fsc-rs.exe` |

- 原始日志 / 截图不入库（PIPE-EVID-005），仓内只留摘要、关键行与上表哈希定位。
