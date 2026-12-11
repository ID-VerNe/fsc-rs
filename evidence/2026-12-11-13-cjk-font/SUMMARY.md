# #13 Draw 页 egui 中文 tofu — 字体回退链修复取证（PR #58）

对应 issue #13、PR #58。本 SUMMARY 覆盖 egui 文本栈 CJK 回退链的装载实现、字形命中断言、缺字体降级与「改坏看红」闭环；`src/editor/raster.rs` 画布内文字栅格化是另一条路径，本轮未实测（见第 7 节 residual）。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4，cargo 1.97.0 |
| 字体源 | 运行时读 `C:\Windows\Fonts`；实测存在 `msyh.ttc`、`msyhbd.ttc`、`simhei.ttf`、`simsun.ttc`、`tahoma.ttf` |
| 构建 profile | `test`（debug），命令 `cargo test --offline` |
| 冷启动声明 | 单测无头执行，不拉起 GUI；无残留进程需要清理 |

## 2. 被测对象

- `src/editor/host_ui.rs`：`install_theme` 字体装载块；新增 `CjkFace` / `CJK_FACES` / `load_system_font` / `attach_cjk_fallback` / `build_font_definitions`。
- 范围外：`src/editor/raster.rs` 画布内文字栅格化字体路径（本轮未改动、未实测）。

## 3. 方法

1. 基线：master `769de7d` 跑 `cargo test --offline`，记录原始结果。
2. 实现：装载 CJK 回退链并补 4 条单测；再跑 `cargo test --offline` 记录结果。
3. 改坏看红：注释掉 `build_font_definitions` 里的 `attach_cjk_fallback(...)` 调用，跑 `cargo test --offline cjk` 记录红色；还原后重跑转绿。
4. 门禁：`cargo clippy --all-targets --offline`（`RUSTFLAGS=--cap-lints warn`）、`pwsh -NoProfile -File scripts/check-assets.ps1 -All`。

## 4. 期望与实际

### 4.1 单测门禁

- 基线（master `769de7d`，未打补丁）：`running 249 tests` / `test result: ok. 249 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`。
- 补丁后（在 master 249 之上组合 4 条 CJK 用例）：`running 253 tests` / `test result: ok. 253 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`。

新增用例（`editor::host::host_ui::tests`）：

- `cjk_probe_chars_have_nonempty_outlines_in_system_fonts`：对本机可读的 msyh.ttc / simhei.ttf / simsun.ttc 逐一解析，断言 `中`(U+4E2D)、`绘`(U+7ED8)、`对`(U+5BF9) `glyph_id ≠ 0` 且轮廓 `px_bounds` 宽高 > 0；一台机器至少一个 CJK 面可读。
- `missing_cjk_faces_leave_builtin_chain_intact`：模拟全部 CJK 文件缺失，不 panic、链非空、不引用任何缺失面。
- `loaded_cjk_faces_appended_in_order_to_both_families`：已加载 CJK 面按 `msyh → simhei → simsun` 顺序追加到 Proportional 与 Monospace 两个 family。
- `cjk_faces_are_in_the_built_fallback_chain`：`build_font_definitions` 产出的两条链都含已加载 CJK 面；Proportional 链首为 Tahoma；链上每个名字都能在 `font_data` 解析到。

### 4.2 字形命中

探针字符取自 zh-CN 资源表真实文案：`中`（`中文`）、`绘`（`绘制`）、`对`（`对齐` / `对象`）。每个本机可读 CJK 面下三者均 `glyph_id != 0`，轮廓 `px_bounds` 宽高 > 0，未命中 `.notdef`。

### 4.3 改坏看红（PIPE-IMPL-002 / PIPE-CI-002）

- mutation：把 `attach_cjk_fallback(&mut fonts, &cjk_names)` 注释掉（回退链不再挂中文字体）。
- 红色原始输出（mutation 录于最早旧基线 239；最终变基基线 eb710152 为 246，下方 `239 filtered out` 为旧基线原始记录）：`running 4 tests`；`test editor::host::host_ui::tests::cjk_faces_are_in_the_built_fallback_chain ... FAILED`；panic：`no CJK face in Proportional chain: ["tahoma", "Ubuntu-Light", "egui-icons"]`；`test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 239 filtered out`。其余 3 条用例仍绿（字形直解析 / 缺面降级 / 顺序契约不依赖装配链）。
- 还原注释后重跑：`253 passed; 0 failed`，转绿。

### 4.4 门禁

- clippy：无新增告警；`host_ui.rs` 现存 6 条均为基线既有 dead-code / style 命中。
- 资产门：93 个已跟踪文件，未发现违规（无二进制 / 日志 / 截图入库）。

## 5. 偏差

无测量型偏差；n=1 本机（VERENEDES14，zh-CN 环境），不外推到其它机型或系统语言。字形命中以 ab_glyph 解析闸门 + 轮廓非空判定，未做像素级栅格比对。

## 6. 结论

- egui 文本栈具备 CJK 回退链：Tahoma 为拉丁首选，CJK 面按 `msyh → simhei → simsun` 顺序在链后命中；缺字体时优雅降级，不 panic、不留空链。
- 门禁 253 passed / 0 failed；改坏看红 1 failed → 还原转绿，闭环。

## 7. 未覆盖与不确定

- 未拉起 GUI 目视中文实际渲染；留待合并后独立 Verifier 真机回签（与 #13 既有验证口径一致）。
- 非中文 Windows / 系统 CJK 字体被裁剪的机器未复测；该环境链回退到 egui 内置面，英文正常、中文仍可能 tofu。
- residual：`src/editor/raster.rs` 画布内文字路径本轮未测；若后续复测命中 tofu，另开 issue 跟进，不在本 PR 修改。

## 8. 证据清单

原始测试 stdout 留存于 PR #58「测试」段（出仓，不入库）；本 SUMMARY 记录关键行与结论。字体二进制未拷贝进仓库，运行时只从 `C:\Windows\Fonts` 读取。
