# #47 预览工具栏跟随 icon_size 档位 + 分档托盘图标 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4，rustc / cargo 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-47`；未跑 `cargo fmt`（#38 全仓未 rustfmt 基线） |

## 2. 被测对象

- 基线 commit：`86174c2`（origin/master，合并 PR #67）。
- 分支 / worktree：`feat/47-preview-icon-tier` / `.worktrees/wt-47`。
- 对应 issue：#47；PR：#69。
- 构建 profile：`cargo test --offline`（dev 测试 target）。
- 被测行为项：
  1. `src/preview.rs` 预览工具栏原对 `icon_size` 零引用，按钮固定 28 px 封顶，三档同形。
  2. `src/shell.rs` 托盘各档复用 `LoadIconA(IDI_APPLICATION)`，换档托盘可见变化有限。
  3. 窄窗下工具栏溢出按钮的绘制与命中行为。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行（263 全绿，与基线口径一致）。
2. 打补丁：抽出 `toolbar_metrics(tier)` / `toolbar_layout(...)` / `tray_icon_for(tier)` 纯函数；绘制与命中走同一布局；托盘按档位尺寸 `LoadImageA`；换档后失效重绘已开预览。
3. 改坏看红（PIPE-CI-002），每条变异后只跑受影响用例，贴原始输出，再还原复跑全量：
   - 变异 A（工具栏边长夹取）：临时去掉 `TOOLBAR_ROW_H` 封顶 → 期望夹取断言变红。
   - 变异 B（托盘档位尺寸）：临时把 `tray_icon_for` 的 `size` 写死 16 → 期望托盘映射断言变红。
4. 还原后全量 `cargo test --offline` 转绿；推送后核对 CI `build` 与资产门。
5. 样本次数：单测 1 轮基线 + 1 轮补丁后全量；变异红各 1 轮；n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 基线（未打补丁）

命令：`cargo test --offline`

```
running 263 tests
test result: ok. 263 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.34s
```

判定：PASS（与既有 263 基线一致）。

### 4.2 变异 A · 工具栏边长夹取（红）

命令：`cargo test --offline toolbar_metrics_are_monotonic`

```
thread 'preview::tests::toolbar_metrics_are_monotonic_and_capped_to_the_row_band' (24080) panicked at src\preview.rs:2357:13:
edge 36 overflows the row band
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 267 filtered out; finished in 0.00s
```

判定：红记录成立 —— 去掉行高夹取后，Large 档边长 36 越过 34 px 行高，被封顶断言捕获。

### 4.3 变异 B · 托盘档位尺寸（红）

命令：`cargo test --offline tray_icon_for`

```
thread 'shell::tests::tray_icon_for_maps_each_tier_to_its_logical_edge' (4528) panicked at src\shell.rs:1386:9:
assertion `left == right` failed
  left: [16, 16, 16, 16]
 right: [16, 20, 24, 32]
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 267 filtered out; finished in 0.01s
```

判定：红记录成立 —— 档位尺寸被写死 16 后，四档递增映射断言捕获。

### 4.4 还原后全量（绿）

命令：`cargo test --offline`

```
running 268 tests
test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.88s
```

判定：PASS（263 基线 + 新增 5 条：工具栏单调/封顶、宽窗全保留、窄窗截断、Small 基线几何、托盘档位映射）。

### 4.5 CI（run 48855062460，`build` success）

```
running 268 tests
test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.46s
```

资产 / 隐私门：

```
检查结束: 未发现违规。
```

CI 链接：https://github.com/ID-VerNe/fsc-rs/actions/runs/48855062460

## 5. 偏差

- 本轮为 headless 单测取证，n=1；未在物理桌面目视四档预览工具栏与托盘图标观感，该部分留待 Verifier 真机回签（`st/verify-pending · needs-live-verify`）。
- 托盘尚未接入仓库内多尺寸 `.ico` 位图资产：`TrayIconSpec.resource` 仍指向系统 stock 占位图标，仅按档位逻辑边请求加载；distinct 位图观感留待后续资产单。未新增任何 PNG/ICO 二进制。

## 6. 结论

- `pass`（headless 回归口径）：预览工具栏改读共享档位槽并按档位派生尺寸/间距、夹取行高；托盘按档位选尺寸；窄窗溢出按钮截断且不可点穿；单调递增、封顶不破、窄窗夹取、托盘映射四条契约红绿齐全。
- 真机观感（四档预览工具栏按钮大小可区分、托盘图标随换档可见变化、窄窗不挤第二行）未在本轮闭环，归 #47 回签清单，不关单。

## 7. 人工回签步骤（headless 无法覆盖）

1. 启动应用，托盘右键图标尺寸菜单依次切到 Small / Medium / Large / XL。
2. 每档各打开一次预览窗（任意截图模式进入），目视顶部两排工具栏：按钮边长随档位增大，且最高档不压第二行；窗口拖窄到约 100 px 宽时，溢出按钮被截断、点击溢出区域不触发对应命令。
3. 每档观察托盘图标：尺寸/密度随档位变化；切回 Small 复现基线外观。
4. 换档时预览窗若已打开，应在下次重绘后即显示新档位，无需重启。

## 8. 未覆盖与不确定

- 未验高 DPI / 缩放比例下的工具栏像素换算（沿用既有 GDI 坐标，未引入 HiDpi 换算）。
- 托盘 stock 图标在不同 Windows 版本下的实际渲染尺寸由系统托盘决定，本单只锁定请求档位边与映射纯函数。
- 未改动 `rail_width` 单一派生契约、左轨视觉风格、热键与保存链路（issue 非目标）。

## 9. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 基线测试日志 `target-47-baseline.log` | 出仓（agent 工作区，不入库） | `.worktrees/` |
| 变异 A 红日志 `target-47-red-a.log` | 出仓 | `.worktrees/` |
| 变异 B 红日志 `target-47-red-b.log` | 出仓 | `.worktrees/` |
| 还原后绿日志 `target-47-green-final.log` | 出仓 | `.worktrees/` |
| CI 日志 `target-47-ci.log` | 出仓 | `.worktrees/` |
