# #38 全仓 rustfmt 基线 + 测试模块 erasing_op 清零 取证摘要

## 1. 环境矩阵

| 机型 | 系统版本 | 固件 | 连接方式 | 备注 |
|---|---|---|---|---|
| VERENEDES14 本机桌面 | Windows（PowerShell 7.6.4，rustc / cargo 1.97.0） | — | 本机直连 | 离线 `cargo test --offline` / `cargo clippy --all-targets --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-38`；`CARGO_INCREMENTAL=0`、`RUSTC_WRAPPER=''`；未新增 cargo 依赖 |
| GitHub Actions windows-latest | 同 runner 镜像 | — | CI `build` job | fresh 构建，门禁以 CI 汇总为准（最终 head run 48896635580；impl run 48892927094） |

## 2. 被测对象

- 基线 commit：`10c01f8`（origin/master，PR #70 合并后）。
- 分支 / worktree：`chore/38-rustfmt` / `.worktrees/wt-38`。
- 对应 issue：#38；PR：#76；代码承载 commit `21d4a2a`，最终 head commit `a3b9f7c`（仅证据回填 + ci.yml 注释口径修正）。
- 构建 profile：dev 测试 target，离线构建。
- 被测行为项：
  1. 全仓 `cargo fmt --all` 落地格式化基线；仓库无 `rustfmt.toml` / `.rustfmt.toml`，使用 rustfmt 默认配置。
  2. `src/editor/board.rs` 测试模块 13 条 correctness 组（deny-by-default）`erasing_op` 命中清零；测试语义不变（断言读取的仍是同一角点像素）。
  3. CI 新增 `rustfmt --check` 步骤（置于 clippy 之前）；clippy 保留 `--cap-lints warn` 兜底，剩余 warn 级历史告警归 follow-up issue #75。

## 3. 方法

1. 基线：worktree 内先取 `cargo test --offline`、`cargo fmt --check`、`cargo clippy --all-targets --offline`（不加 cap）原始输出，记录条数与退出码。
2. 格式化：worktree 内 `cargo fmt --all`；只在该 worktree 内跑 fmt，未触碰主工作区。
3. 逐条复核 13 条 `erasing_op`：均为角点 (row 0, col 0) 像素索引里的 `0 * 12` / `(0) * 4` 零乘表达式，改为等价直白索引（字节 0 = R 通道、字节 3 = A 通道），断言值与读取位置不变。
4. 改后复跑：`cargo fmt --all -- --check`、`cargo clippy --all-targets --offline`（不加 cap 与加 cap 各一轮）、`cargo test --all-targets --offline`。
5. 自查：`git diff -w --ignore-blank-lines` 逐条核对，除 erasing_op 等价改写外，其余 hunk 全部为换行/缩进/导入排序类格式调整；无未说明的语义改动。
6. 样本次数：基线 1 轮 + 补丁后全量 1 轮；CI fresh 构建 1 轮。n=1，未外推其它机型 / 版本。

## 4. 期望与实际

### 4.1 基线（未打补丁，master `10c01f8`，本地无 cap）

命令：`cargo fmt --check`

```
EXIT=1；输出 5957 行（Diff 头 + 上下文 + 行级差异）。
```

命令：`cargo clippy --all-targets --offline`（不加 cap）

```
EXIT=101
erasing_op（this operation will always return zero）= 13 条，全部位于 src/editor/board.rs 测试模块
warning 汇总：example "spike_eframe" 1；bin "fsc-rs" 122；bin "fsc-rs" test 141（112 条重复）
```

命令：`cargo test --offline`

```
running 271 tests
test result: ok. 271 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.36s
```

判定：PASS（271 全绿基线，与既有口径一致）。

### 4.2 补丁后（本地）

命令：`cargo fmt --all -- --check`

```
EXIT=0；无输出（格式干净）。
```

命令：`cargo clippy --all-targets --offline`（不加 cap）

```
EXIT=0
erasing_op = 0 条
warning 汇总：example 1；bin 122；bin test 133（112 条重复）
```

命令：`cargo clippy --all-targets --offline`（`RUSTFLAGS=--cap-lints warn`，对齐 CI 路径）

```
EXIT=0
warning 汇总：example 1；bin 122；bin test 133（112 条重复）
```

命令：`cargo test --all-targets --offline`

```
running 271 tests
test result: ok. 271 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.68s
Running unittests examples\shot.rs        -> 0 tests
Running unittests examples\spike_eframe.rs -> 0 tests
```

判定：PASS（271 全绿，格式化未改变行为；erasing_op deny 命中清零）。

### 4.3 CI fresh 构建（最终 head run 48896635580，`build` job，5m37s，全绿；impl run 48892927094）

```
✓ checkout
✓ rustfmt --check
✓ clippy (warn-level)
✓ test
✓ assets / privacy gate
```

clippy（CI 汇总，fresh 构建；本地增量缓存条数略低，以 CI 为准）：

```
warning: `fsc-rs` (example "spike_eframe") generated 1 warning
warning: `fsc-rs` (bin "fsc-rs") generated 129 warnings
warning: `fsc-rs` (bin "fsc-rs" test) generated 142 warnings (119 duplicates)
erasing_op = 0 条（CI 日志无 `will always return zero` / `erasing_op` 命中）
```

test（CI 原始输出）：

```
running 271 tests
test result: ok. 271 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.86s
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

资产 / 隐私门（CI 原始输出）：

```
检查结束: 未发现违规。
```

CI 链接（最终 head）：https://github.com/ID-VerNe/fsc-rs/actions/runs/48896635580 ；impl run：https://github.com/ID-VerNe/fsc-rs/actions/runs/48892927094

### 4.4 规模（`git diff --stat`，相对 `10c01f8`）

```
27 files changed, 2622 insertions(+), 797 deletions(-)
```

其中 26 个 Rust 文件为 rustfmt 格式化；`.github/workflows/ci.yml` 为本单 CI 改动（新增 rustfmt --check 步骤、更新 clippy 注释）。连同证据台账共 30 文件、2781 insertions / 797 deletions。

### 4.5 残留 warn 级告警（CI 日志按 lint 归类，143 条 URL 命中）

| lint | 条数 | lint | 条数 |
| --- | --- | --- | --- |
| unnecessary_cast | 45 | if_same_then_else | 4 |
| field_reassign_with_default | 15 | enum_variant_names | 3 |
| chunks_exact_to_as_chunks | 12 | manual_div_ceil | 3 |
| manual_c_str_literals | 12 | manual_range_patterns | 2 |
| unnecessary_mut_passed | 11 | upper_case_acronyms | 2 |
| too_many_arguments | 6 | int_plus_one | 2 |
| doc_lazy_continuation | 5 | 其余单条 lint | 16 |
| identity_op | 5 | | |

文件分布（22 个文件）：`examples/spike_eframe.rs` 1；`src/capture/freeze.rs` 1、`hit.rs` 4、`magnifier.rs` 3、`mod.rs` 2、`overlay.rs` 14、`scroll.rs` 25、`tips.rs` 8、`window_overlay.rs` 12；`src/config/settings.rs` 2、`tpf0.rs` 1；`src/editor/board.rs` 18、`clipboard.rs` 1、`host_ui.rs` 5、`host.rs` 1、`model.rs` 5、`raster.rs` 9；`src/image.rs` 2；`src/main_panel.rs` 4；`src/main.rs` 3；`src/preview.rs` 13；`src/shell.rs` 9。全部为 `#[warn]` 默认级别，归 #75 分批清理。

## 5. 偏差

- 残留 warn 级 clippy 告警未在本 PR 清理（避免格式化 diff 再被语义修复淹没），已立 follow-up issue #75 分批跟踪；本 PR 不声称 0 warning。
- 本地增量缓存下 clippy 条数（bin 122 / test 133）低于 CI fresh 构建（bin 129 / test 142）；门禁口径以 CI 汇总为准，差异来自未全量重-lint 的缓存单元，不影响 erasing_op 清零结论。
- 本单为 headless 构建 / 测试 / lint 取证，未在真机目视界面；格式化不改渲染路径，观感回归不在本单闭环。
- 同模块残留的 `identity_op`（`1 * 12 + 1`、`6 * 12 + 0` 等 5 条）一并归入 #75，不在本 PR 夹带。

## 6. 结论

- `pass`（构建 / 测试 / lint 口径）：全仓 rustfmt 基线已提交，`cargo fmt --check` 在本地与 CI 均干净；13 条 `erasing_op` deny 命中清零，`cargo test --all-targets --offline` 维持 271 passed / 0 failed；CI 新增格式门禁步骤且全绿。
- 剩余 warn 级历史告警归 #75；真机观感与后续门禁收紧（去 cap、挂 `-D warnings`）留待 #75 闭环，不关 #38。

## 7. 人工回签步骤（headless 无法覆盖）

1. 拉本分支后在本机跑 `cargo fmt --check`，确认无差异；`cargo test --all-targets --offline` 271 全绿。
2. 抽查 Draw / 捕获 / 预览界面渲染与基线一致（格式化不应带来可见变化）。

## 8. 未覆盖与不确定

- 未在跨平台矩阵验证（issue 明确不做）；CI 仅 windows-latest。
- 残留告警的逐条语义风险未在本单判定；#75 批量清理时遇疑问须单独转 issue，不猜语义。
- 未改动 Win32 FFI 签名、保存 / 捕获链路与界面几何。

## 9. 证据清单

| 文件 | SHA256 | 存放位置 |
|---|---|---|
| 基线测试日志 `baseline-test.txt` | 出仓（agent 工作区，不入库） | `.worktrees/target-38/` |
| 基线 fmt 检查 `baseline-fmt-check.txt` | 出仓 | `.worktrees/target-38/` |
| 基线 clippy（无 cap）`baseline-clippy-nocap.txt` | 出仓 | `.worktrees/target-38/` |
| 补丁后 clippy（无 cap）`post-clippy-nocap.txt` | 出仓 | `.worktrees/target-38/` |
| 补丁后 clippy（cap）`post-clippy-cap.txt` | 出仓 | `.worktrees/target-38/` |
| 补丁后测试 `post-test.txt` | 出仓 | `.worktrees/target-38/` |
| CI 日志 `ci-run-log.txt`（impl run 48892927094） | 出仓 | `.worktrees/target-38/` |
| CI 日志 `ci-run-log-final.txt`（最终 head run 48896635580） | 出仓 | `.worktrees/target-38/` |
