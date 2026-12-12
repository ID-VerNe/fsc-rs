# #78 shell / 预览生命周期解耦 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4；cargo / rustc 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-78`、`CARGO_INCREMENTAL=0`、`RUSTC_WRAPPER=''`；未新增 cargo 依赖；未在主工作区改动 |

## 2. 被测对象

- 基线 commit：`ca485bd`（origin/master，PR #80 合并）。
- 分支 / worktree：`fix/78-shell-lifecycle` / `.worktrees/wt-78`。
- 对应 issue：#78；PR：[#81](https://github.com/ID-VerNe/fsc-rs/pull/81)；代码提交 `3614dfb06d53b01488f0ed143efb32c91f5ad399`。
- 构建 profile：`cargo test --offline`（dev 测试 target）；release 本机 E2E 七场景 exe：`target-78/release/fsc-rs.exe`，SHA256 `32FD7A9F5E79A43C793BFE5A884E6EC556E47FDA33FCEB45D9A5F393D7345786`，9,891,328 B。行尾归一化 LF 后重构建的复检 exe：SHA256 `61FB137BD88E70E071F095F0607CE7FA01EFF00A7D0DF2E40DFEB4E2657870A8`，9,891,328 B（仅复跑 WindowFlow / Save，见 4.5）。
- 被测行为项：
  1. 预览 / 壳 `WM_DESTROY` 不再 `PostQuitMessage`，避免残留 `WM_QUIT` 打断外壳主消息循环。
  2. 无选区 Ctrl+C 不再回退整图复制；复制失败保留预览并给提示。
  3. 另存为对话框空初始目录传空指针（空 `Vec` 的悬挂非空地址被 common dialog 解引用导致 `0xC0000005`）。
  4. 二次预览复用已注册窗口类（`ERROR_CLASS_ALREADY_EXISTS` 1410 视为可复用，不再判创建失败），支撑连续往返。
  5. 回归单测：关闭预览 / Draw 只产生可见性动作、无退进程信号；`Saved` 到达前不得关闭 Draw；无选区复制不关闭预览；空缓冲指针为空。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录 271 passed / 0 failed（与既有基线一致）。
2. 打补丁后 `cargo test --offline` 全量；变异红：临时把整图回退加回 `copy_selection`，只跑受影响用例，贴原始输出，再还原复跑全量。
3. 红绿闭环后 `cargo build --release --offline`，用 PowerShell 5.1（`powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e-acceptance.ps1 -Scenario <名> -Exe <exe>`）复跑七场景：WindowFlow、Save、Save -DefaultSavePath、EscapeClose、Copy、CopyNoSelection、RoundTrip；报告目录 `tests/out/acceptance/<时间戳>`。
4. 样本次数：单测基线 1 轮 + 变异红 1 轮 + 还原全量 1 轮；E2E 每场景 1 轮，n=1，未外推其它机型 / 版本。冷启动声明：每个场景由 `Start-App` 冷启动独立进程，场景间无残留 `fsc-rs.exe`。

## 4. 期望与实际

### 4.1 基线红（release `24739D36…`，未打补丁）

基线 E2E 报告（本机 `tests/out/acceptance/`，原始日志出仓，不入库）：

| 场景 | 基线签名（原始 RESULT.md 关键行） |
| --- | --- |
| Copy `20261212-132354` | `[FAIL] copy.process-alive — 进程已退出` |
| EscapeClose `20261212-132926` | `[FAIL] escape.process-alive — 进程已退出 exitCode=` |
| Save -DefaultSavePath `20261212-133108` | `[FAIL] save.process-alive — 进程已退出 exitCode=`；`[FAIL] save.file-created — 默认临时路径下没有新文件` |
| CopyNoSelection `20261212-133315` | `[FAIL] copy.noselection.process-alive — 进程已退出 exitCode=` |
| RoundTrip `20261212-132823` | `[FAIL] roundtrip.round2.exception — preview did not appear`（基线进程在第二轮前退出） |

### 4.2 变异红（无选区复制用例）

命令：`cargo test --offline copy_without_selection`（整图回退恢复后）

```
failures:
    preview::tests::copy_without_selection_reports_failure_and_keeps_preview_open

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 273 filtered out; finished in 0.01s
```

判定：红记录成立 —— 整图回退存在时 `copied` 为 true，被「不复制、不关闭预览」断言捕获。

### 4.3 还原后全量（绿）

命令：`cargo test --offline`

```
test result: ok. 275 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.86s
```

### 4.4 release E2E（最终 exe `32FD7A9F…`）

| 场景 | 结果 | 报告目录（`tests/out/acceptance/`） | RESULT.md SHA256（前 16） |
| --- | --- | --- | --- |
| WindowFlow | PASS 4/4 | `20261212-154602` | `D5169FCAA3B621F7` |
| Save | PASS 6/6 | `20261212-154609` | `B7F20C26E2433055` |
| Save -DefaultSavePath | `save.process-alive` PASS；`save.file-created` / `preview-restored` / `preview-foreground` / `draw-hidden` FAIL | `20261212-154619` | `FABF023064928143` |
| EscapeClose | PASS 3/3 | `20261212-154628` | `9F098B2C1F6D548E` |
| Copy | `copy.process-alive` PASS；`copy.preview-closed` / `copy.clipboard-image` FAIL | `20261212-154644` | `63A2E69C5DF611DE` |
| CopyNoSelection | PASS 2/2 | `20261212-154653` | `96136F5A31892DEE` |
| RoundTrip | PASS 11/11（两轮预览均打开、进程存活、Draw 关闭） | `20261212-154701` | `D355487E902F1BEA` |

### 4.5 行尾归一化后复检（复检 exe `61FB137B…`）

提交历史重写后，用归一化 LF 的代码重构建 release，复跑打包/落盘关键路径：

| 场景 | 结果 | 报告目录（`tests/out/acceptance/`） |
| --- | --- | --- |
| WindowFlow | PASS 4/4（预览可见/前台、Draw 前台、预览隐藏） | `20261212-171035` |
| Save | PASS 6/6（进程存活、落盘 2,826,258 B、预览恢复/前台、Draw 隐藏） | `20261212-171043` |

复检理由：仅归一化行尾、未改产品逻辑；按要求至少复跑 WindowFlow + Save 确认打包/落盘无回归，其余五场景结果沿用 4.4。

## 5. 偏差

- n=1，E2E 单轮本机样本；未在物理多机型 / 多分辨率复测，未做 A/B/A 三次比对。
- `Save -DefaultSavePath` 的 4 项 FAIL 不属于 #78 验收口径：本轮只要求进程存活（已 PASS）；默认路径可见性、另存为对话框入口归 #48，保存成功后关闭 Draw 回签归 #51。
- `Copy` 选区内剪贴板位图未闭环：进程存活已修复，但选区未在 E2E 注入路径上登记，剪贴板未写入位图；该路径归 #52，未在本轮闭环。

## 6. 结论

`pass`（限本单段生命周期口径）：关闭 Draw / 预览不再通过泄漏的 `WM_QUIT` 终止进程；Esc 关闭预览后回主面板、无选区 Ctrl+C 保留预览、连续两轮往返无孤儿窗口 / 进程均已转绿；新增 4 条回归单测钉住关闭路径与保存回包不变量。

未闭环项：有选区 Ctrl+C 的剪贴板位图复制（#52）、默认路径落盘与另存为入口（#48）、Ctrl+S 保存后关闭 Draw 的真机回签（#51）。本 PR 不关闭 issue #78。

## 7. 未覆盖与不确定

- 有选区 Ctrl+C 的剪贴板同像素复制：调试期注入的 `WM_LBUTTONDOWN` 未到达预览窗口过程（鼠标选区未登记），根因未在本轮定位；剪贴板 DIB 写入链路本身（#52 已修 DIB header）未单独真机验证。
- 未测高 DPI / 多显示器跨屏拖拽下的选区坐标映射；未改截图 / 剪贴板裁剪算法。
- 默认路径对话框在本机是否弹出、对话框取消后的面板/预览恢复路径，未在本轮取证（#48 / #51）。
- release exe 的 Windows 子系统与 PE `Subsystem=2` 门禁归 #77，本轮未触碰。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 变异红日志 `preview-noselection-red.log` | `89A9229A9FADA615E014CA504AAB58C4496457BDD3E91DAAD7AB69CDBDE3A2D4` | 出仓：`.worktrees/wt-78/tests/out/mutation-78/` |
| 七场景 E2E RESULT.md / 进程日志 / 窗口截图 | 见 4.4 表 RESULT.md 哈希；原始日志出仓 | 出仓：`.worktrees/wt-78/tests/out/acceptance/20261212-1546*` |
| 基线红 E2E 报告（release `24739D36…`） | 见 4.1 表目录 | 出仓：`fsc-rs/tests/out/acceptance/20261212-13*` |
| CI 日志（head green run `48955482802`） | build success，rustfmt/clippy/test/assets-privacy gate 全 success：https://github.com/ID-VerNe/fsc-rs/actions/runs/48955482802 | 见 PR 正文「测试」段 |

- 原始日志 / 截图不入库（PIPE-EVID-005），仓内只留摘要、关键行与上表哈希定位。
