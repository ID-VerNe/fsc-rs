# #49 Draw 窗口标题 / 预览 px 残留硬编码 + 色板提示放置统一 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4，rustc 1.97.0 / cargo 1.97.0） | — | 本机直连 | 离线 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-49` |

## 2. 被测对象

- 首轮基线 commit：`cb4c180`（origin/master，合并 PR #64）；评审后 rebase 到 `e68dbb0`（origin/master，#48/PR #65 已合并）。
- 分支 / worktree：`fix/49-i18n-residue` / `.worktrees/wt-49`。
- 对应 issue：#49；PR：#67。
- 构建 profile：`cargo test --offline`（dev 测试 target）；未跑 `cargo fmt`（#38 全仓未 rustfmt 基线）。
- 被测行为项：
  1. `eframe::run_native` 应用名硬编码 `"Draw"`（`src/editor/host.rs:337`）。
  2. 预览信息条英文单位 `px` 硬编码（`src/preview.rs:776`）。
  3. 色板色样 RGB 提示走 egui 默认下方放置（`src/editor/host.rs:843`）。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行（258 全绿，与 #53 基线口径一致）。
2. 打补丁：三处残留改走 `src/i18n.rs` 资源表 / 共享 `widget_tooltip` 放置策略；新增色板放置策略单测。
3. 改坏看红（PIPE-CI-002），每条变异后只跑受影响用例，贴原始输出，再还原复跑全量：
   - 变异 A（键集合对称）：临时从 ZH 表删除 `fld.rgb` → 期望键集合断言变红。
   - 变异 B（值非空 / 防 key 回落）：临时把 EN `draw.dimensions` 值改成键名本身 → 期望泄漏断言变红。
   - 变异 C（放置策略）：临时把 `tooltip_placement` 的「上方优先」翻成「始终下方」→ 期望色板用例及既有上方放置用例变红。
4. 还原后全量 `cargo test --offline` 转绿。
5. 样本次数：单测 1 轮基线 + 1 轮补丁后全量；变异红各 1 轮；n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 基线（未打补丁）

命令：`cargo test --offline`

```
test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.80s
```

判定：PASS（与既有 258 基线一致）。

### 4.2 变异 A · 键集合对称（红）

命令：`cargo test --offline both_tables_have_the_same_key_set`

```
thread 'i18n::tests::both_tables_have_the_same_key_set' (27724) panicked at src\i18n.rs:872:9:
assertion `left == right` failed: en-US and zh-CN key sets differ
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 258 filtered out; finished in 0.00s
```

判定：红记录成立 —— ZH 缺键被键集合对称断言捕获。

### 4.3 变异 B · 值非空 / 防 key 回落（红）

命令：`cargo test --offline every_value_is_non_empty_and_not_a_key_leak`

```
thread 'i18n::tests::every_value_is_non_empty_and_not_a_key_leak' (32476) panicked at src\i18n.rs:880:17:
assertion `left != right` failed: draw.dimensions leaks the key itself as its translation
  left: "draw.dimensions"
 right: "draw.dimensions"
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 258 filtered out; finished in 0.00s
```

判定：红记录成立 —— 值回落成键名被非空 / 非泄漏断言捕获。

### 4.4 变异 C · 放置策略（红）

命令：`cargo test --offline tooltip_`

```
thread 'editor::host::host_ui::tests::swatch_tooltip_uses_the_same_placement_strategy_as_other_widgets' (7584) panicked at src\editor\host_ui.rs:3316:9:
thread 'editor::host::host_ui::tests::tooltip_never_covers_the_pointer_hotspot' (29496) panicked at src\editor\host_ui.rs:3300:13:
thread 'editor::host::host_ui::tests::tooltip_sits_above_the_icon_when_there_is_room' (50100) panicked at src\editor\host_ui.rs:3173:9:
thread 'editor::host::host_ui::tests::tooltip_height_fits_a_wrapped_two_line_text' (22044) panicked at src\editor\host_ui.rs:3272:9:
thread 'editor::host::host_ui::tests::tooltip_placement_uses_real_headless_galley_metrics' (31560) panicked at src\editor\host_ui.rs:3224:9:
test result: FAILED. 2 passed; 5 failed; 0 ignored; 0 measured; 252 filtered out; finished in 0.01s
```

判定：红记录成立 —— 色板用例与既有上方放置用例同批变红，钉住「同一控件同一策略」。

### 4.5 首轮还原后全量（绿，pre-rebase 记录）

命令：`cargo test --offline`

```
test result: ok. 259 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.72s
```

判定：PASS（258 基线 + 1 条新增色板放置策略用例）。

### 4.6 首轮 CI（pre-rebase，run 48836911178，`build` success）

```
running 259 tests
test result: ok. 259 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.58s
```

CI 链接：https://github.com/ID-VerNe/fsc-rs/actions/runs/48836911178

### 4.7 rebase 到 e68dbb0 后全量（绿）

命令：`cargo test --offline`

```
test result: ok. 263 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.76s
```

判定：PASS（e68dbb0 基线 262 + 1 条新增色板放置策略用例）；#48 保存路径改动与本 PR i18n/px/tooltip 复用共存，无键名冲突。

### 4.8 head CI（run 48845186862，`build` success）

```
running 263 tests
test result: ok. 263 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.75s
```

CI 链接：https://github.com/ID-VerNe/fsc-rs/actions/runs/48845186862

## 5. 偏差

- 本轮为 headless 单测取证，n=1；未在物理桌面目视中文 / 英文两套渲染、标题即时切换与色板提示上方观感，该部分留待 Verifier 真机回签（`st/verify-pending · needs-live-verify`）。
- 预览信息条的对象计数沿用既有占位 `1` 与 `draw.col_objects` 标签，本次未改计数语义。

## 6. 结论

- `pass`（headless 回归口径）：三处残留均已改走资源表 / 共享放置策略；键集合对称、值非空非泄漏、放置策略三条契约红绿齐全。
- 真机观感（中文界面无英文残留、英文界面无中文、色板提示上方不压热点、标题随语言切换）未在本轮闭环，归 #49 回签清单，不关单。

## 7. 未覆盖与不确定

- 未跑真实截图 → 预览 → Draw 往返链路的双语目视；未验语言切换即时性与持久化写回（沿用 #29 回签项）。
- eframe `app_name` 同时写入 viewport `app_id`（存储标识）；本产品不持久化 eframe storage（无 `App::save` / `persistence_path`），故本地化名称无存储状态取舍，该结论基于代码扫描，未做持久化目录实测。
- 未触及其它 tooltip、未批量改品牌名（`FastStone Capture` / `FastStone Editor` 按 issue 非目标保留）。

## 8. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 基线测试日志 `baseline-test.log` | 出仓（agent 工作区，不入库） | `.worktrees/wt-49/` |
| 变异 A 红日志 `red-a-keyset.log` | 出仓 | `.worktrees/wt-49/` |
| 变异 B 红日志 `red-b-leak.log` | 出仓 | `.worktrees/wt-49/` |
| 变异 C 红日志 `red-c-placement.log` | 出仓 | `.worktrees/wt-49/` |
| 还原后绿日志 `green-test.log` | 出仓 | `.worktrees/wt-49/` |
