# #6 Polyline/PLine 工具文案对齐 — 实现侧静态 + 单测证据

对应 issue #6、PR #66。本 SUMMARY 为 Implementer 会话取证；真机工具条目视回签由独立 Verifier 在回签阶段完成（PIPE-MERGE-004），本会话不伪造实测。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4，rustc 1.97.0 / cargo 1.97.0 |
| 仓库 worktree | `.worktrees/wt-6`，分支 `fix/6-tool-label`，rebase 到 `origin/master` = `ec37034`（含 #69/#47 预览图标档位合并） |
| 构建 profile | 本机 `cargo test --offline`；独立 `CARGO_TARGET_DIR`，`RUSTC_WRAPPER=''`、`CARGO_INCREMENTAL=0` |
| 显示 | 系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 单测进程内纯函数断言，无 GUI 循环；本会话 UI 自动化不可用，未驱动 egui 画布 |

## 2. 被测对象

- `src/editor/board.rs` `Tool::label()`：
  - `Tool::Polyline` 产出 `Kind::Polygon`（两点拖拽四角点列），标签由 `Polyline (2-point)` 改为 `Polygon (2-point drag)`。
  - `Tool::PLine` 产出 `Kind::Arrow`（两点连线，`stroke_arrow` 画箭头），标签由 `Polyline (click-click)` 改为 `Arrow (2-point)`。
- `src/i18n.rs` 双语（`EN` / `ZH`）短名、tooltip 与页签标题同步对齐，共 10 条：

  | 键 | 新 EN | 新 ZH |
  | --- | --- | --- |
  | `tool.short.polyline` | Polygon Outline | 多边形轮廓 |
  | `tool.tip.polyline` | Drag a two-point polygon outline | 拖出两点多边形轮廓 |
  | `tool.short.pline` | Arrow | 箭头 |
  | `tool.tip.pline` | Drag a two-point arrow line | 拖出两点箭头线 |
  | `page.pline` | P - Arrow | 箭头 |

- 单测 `tool_labels_match_created_kind`（`src/editor/board.rs`，`mod tests`）：遍历 `Tool::ALL`，对中英两套语言断言 `label()`/`short_name()`/`tooltip()` 名词与 `creates()` 一致——不串其他形状名词；`Polyline` 三者含 Polygon/多边形，`PLine` 三者含 Arrow/箭头；标签两两唯一非空。`every_tool_selects_a_titled_page`（`src/editor/host_ui.rs`）断言页签标题在中英两套下命名 Arrow/箭头，不含 Polyline/折线。

未改动：`creates()` 几何与点列构造、`Tool` 枚举与数值 id、`shortcut()`、其余 i18n 键；未新增 cargo 依赖。

## 3. 方法

1. 基线：在未打补丁的 `d557c40` 上跑 `cargo test --offline`，记录通过数。
2. 补丁：按第 2 节改 `label()` 两条文案、i18n 八条短名/tooltip，扩展 `tool_labels_match_created_kind` 纯函数单测。
3. 转绿：rebase 到 `e68dbb0` 后重跑全量 `cargo test --offline`。
4. 改坏看红：分别把 `short.polyline` / `short.pline` 改回旧矛盾措辞，确认新单测变红；随后还原，重跑转绿。
5. 未做：窗口级工具条目视 / 真机拖拽点选（UI 自动化不可用）；步骤见 PR「验收对照」。

## 4. 期望与实际

### 4.1 门禁原始输出

- 基线（base `d557c40`，未打补丁）：

```
test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.64s
```

- rebase 到 `ec37034`（含 #69/#47 预览图标档位合并）后最终绿（本地 269，含 master 其他已合入 PR 携带用例）：

```
running 269 tests
test editor::board::tests::tool_labels_and_tooltips_are_unique_and_nonempty ... ok
test editor::board::tests::tool_labels_match_created_kind ... ok
test editor::host::host_ui::tests::every_tool_selects_a_titled_page ... ok
test result: ok. 269 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.44s
```

### 4.2 新增/扩展单测

- `tool_labels_match_created_kind`：
  - 每个 `Tool::ALL` 标签非空；全部标签两两唯一。
  - 中英两套语言下，`short_name()`/`tooltip()` 名词与 `creates()` 一致：不串其他形状名词。
  - `Tool::Polyline.creates() == Some(Kind::Polygon)`，三者含 `Polygon`/`多边形`；`Tool::PLine.creates() == Some(Kind::Arrow)`，三者含 `Arrow`/`箭头`。

### 4.3 改坏看红记录

改坏（一）：`tool.short.polyline` 回退为 `Polyline`：

```
test editor::board::tests::tool_labels_match_created_kind ... FAILED

thread 'editor::board::tests::tool_labels_match_created_kind' (51160) panicked at src\editor\board.rs:4676:25:
tool Polyline (Polygon) EnUs text "Polyline" must not name "polyline"

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 258 filtered out
```

改坏（二）：`tool.short.pline` 回退为 `Polyline (click)`：

```
test editor::board::tests::tool_labels_match_created_kind ... FAILED

thread 'editor::board::tests::tool_labels_match_created_kind' (56916) panicked at src\editor\board.rs:4676:25:
tool PLine (Arrow) EnUs text "Polyline (click)" must not name "polyline"

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 258 filtered out
```

改坏（三）：`page.pline` ZH 回退为 `折线`：

```
test editor::host::host_ui::tests::every_tool_selects_a_titled_page ... FAILED

thread 'editor::host::host_ui::tests::every_tool_selects_a_titled_page' (56720) panicked at src\editor\host_ui.rs:3132:13:
PLine page title "折线" (ZhCn) must name Arrow

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 262 filtered out
```

三次改坏均在还原后复跑转绿（见 4.1 最终绿）。

### 4.4 未在单测覆盖的部分

- 工具条目视观感（按钮仅显示图标，可见文案来自 `short_name()/tooltip()` 与页签标题）。
- Line/LLine 与 Polyline 页签（Pencil/铅笔）保留泛称命名，其 Arrow 箭头头由 `Kind::Arrow` 继承，未在本单改名。

## 5. 偏差

- 测量型偏差：**未取得真机样本**（n=1，无实机拖拽/点击数据）；单测通过只证明文案 ↔ 种类对应契约，不等于界面行为已验证（PIPE-IMPL-003）。
- 基线红：issue 症状（文案歧义）的红色表现只在窗口级目视可复现；本会话无窗口自动化，以「改坏看红」（4.3）作为测试有效性证据，未伪造基线真机红。

## 6. 结论

**未通过（待真机目视回签）** — 静态走读 + 单测证据齐全：基线 258 / 0，rebase 到 `ec37034` 后 269 / 0，单测覆盖 label/short/tooltip/页签标题中英两套，改坏看红 3 次后还原转绿。issue #6 遗留的 N2（Fit 估算）、N3（主题高亮）、N4（Highlighter/LineMarker）经核对已由 `392e815` / `2e52514` 覆盖，详见 PR「验收对照」。真机工具条目视留待独立 Verifier 按 PR 步骤回签。

## 7. 未覆盖与不确定

- 未实测按钮在真实指针下的悬停 tooltip 文案与标签对应关系。
- 未测快捷键 F7/F8 与文案重命名后的联动（快捷键未改动，KEYMAP 未动）。
- Line/LLine 与 Polyline 页签泛称命名是否随后续文案清理一并修订，不在本 PR 范围。

## 8. 证据清单

日志留仓外（`*.log` 被资产门拒绝），按 SHA256 定位（前缀 16 / 后 4）：

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| cargo-test-baseline.log | `5174A9278C0DBBAA…64F9` | 基线 258 passed / 0 failed |
| cargo-test-red.log | `26798A82FAF8732E…50BB` | 标签侧改坏看红：Polyline 1 failed |
| cargo-test-red-pline.log | `593EE1FBF43B746E…E35F` | 标签侧改坏看红：PLine 1 failed |
| cargo-test-i18n-red-polyline.log | `76CD9F9258CC36BF…8D3B` | 短名/tooltip 侧改坏看红：Polyline 1 failed |
| cargo-test-i18n-red-pline.log | `281D60ADD645B1AD…8B94` | 短名/tooltip 侧改坏看红：PLine 1 failed |
| cargo-test-i18n-red-page-pline.log | `9D232FA88FDB6032…DC59` | 页签标题侧改坏看红：PLine 1 failed |
| cargo-test-rebased.log | `3B187EF4CC6C92C5…3599` | 首轮 rebase 后 264 passed / 0 failed（历史留档） |
| cargo-test-rebased2.log | `F4558F3B5748DC8A…D877` | 二次 rebase 到 master `ec37034` 后 269 passed / 0 failed |

CI：PR #66 head `build` 门禁（clippy + `cargo test --all-targets` + 资产门），head run 链接见 PR Checks 段；`cargo test --all-targets` 269 passed / 0 failed，本地 `cargo test --all-targets --offline` 同为 269。
