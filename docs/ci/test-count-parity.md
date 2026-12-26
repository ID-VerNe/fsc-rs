# 测试计数一致性（本机 ↔ CI）诊断记录

> 对应 issue：#43 `test(ci): 同一源码树 cargo test 计数不一致（220 vs 221，两侧 0 failed）`
> 诊断基线：master `c9c45402e241d21b9c94b66e7a60ef7b9f57777b`（258/0）；本单分支已 rebase 到 `ec37034b2f20e3df962328fe94df636c3a0a01ee`（#47 合入后），当前树 268/0（本机与 master run `48862450538` 名单一致）
> 诊断日期：2026-12-11（Windows 本机；CI 为 `windows-latest`）

## 1. 现象回顾（来自 issue #43，历史快照）

#43 记录：同一份源码树在不同环境下 `cargo test` 通过数差 1，两侧均 `0 failed`：

- 本机（master `edcf0c5`、PR #36 CI run 1 head `5fe12ad`）：**220 passed**
- PR #36 CI run 3（head `6278c9a`）：**221 passed**

评审复核已排除「多出的一条是 #27 新增测试」：`fe84f66`（#27 的 commit）**不是** `6278c9a` 的祖先。

本单在**当前 master** 上重新实证：导出本机 `--all-targets --list` 完整用例名清单，与最近 CI run 日志里的 `running N tests` 及逐条用例名做 diff，定位「只在 CI / 只在本机 / 同名不同 cfg」的用例。

## 2. 诊断方法与复现命令

### 2.1 环境约定

```powershell
# 代理间歇 TLS flap 时直连；独立 CARGO_TARGET_DIR；offline；不跑 cargo fmt
$env:PATH = "C:\WINDOWS\System32;C:\WINDOWS;C:\Program Files\Git\cmd;C:\Program Files\GitHub CLI;$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:RUSTC_WRAPPER = ''
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_TARGET_DIR = '<独立目录，不与主工作区混用>'
Remove-Item Env:HTTP_PROXY -ErrorAction SilentlyContinue
Remove-Item Env:HTTPS_PROXY -ErrorAction SilentlyContinue
Remove-Item Env:ALL_PROXY -ErrorAction SilentlyContinue
```

### 2.2 本机清单导出（与 CI 同一口径 `--all-targets`）

```powershell
# 用例名清单（--list），逐条用例名落盘到 agent 工作区，不入库大清单
cargo test --offline --all-targets -- --list

# 实跑结果行（计数 / passed / failed / ignored / filtered）
cargo test --offline --all-targets

# 口径对照：默认 target（不带 --all-targets）
cargo test --offline -- --list
```

### 2.3 CI 日志抓取

```powershell
gh run list --workflow ci.yml --limit 10 --json databaseId,headSha,event,conclusion,createdAt,displayTitle
gh run view <run-id> --log
```

日志解析规则：

- 每个测试 target 一行 `running N tests`；CI 命令为 `cargo test --all-targets`（见 `.github/workflows/ci.yml` 的 `test` 步骤）。
- 逐条用例名形如 `test <用例全路径> ... ok`；早期 run 日志第二列为 `UNKNOWN STEP`，正则按宽松字段匹配。
- 结果行形如 `test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s`。

## 3. 实证结果

> 快照：诊断基线 `c9c4540` 为 258/0；`e68dbb0`（#48 合入后）为 262/0；`86174c2`（#49）为 263/0；当前树 `ec37034`（#47 再 +5）为 268/0。下列 CI run 按对应 head 标注计数。

### 3.1 本机

| 口径 | 用例数 | 结果行原文 |
|---|---|---|
| `cargo test --offline --all-targets -- --list`（`ec37034` 树） | 268 | —（列举模式） |
| `cargo test --offline --all-targets`（`ec37034` 树实跑） | 268 | `test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.72s` |
| `cargo test --offline -- --list`（默认 target 对照，`ec37034` 树） | 268 | —（列举模式） |

### 3.2 CI

| run | head | event | running 用例数 | 结果行原文 |
|---|---|---|---|---|
| `48818530907` | `c9c4540` | push（#59 合并） | 258 | `test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.22s` |
| `48824781237` | `e2fc0dc` | pull_request（本 PR #63，旧 head） | 258 | `test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.25s` |
| `48843301034` | `e68dbb0` | push（#65/#48 合并） | 262 | `test result: ok. 262 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.89s` |
| `48850903320` | `86174c2` | push master（#67/#49 合并） | 263 | `test result: ok. 263 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.02s` |
| `48862450538` | `ec37034` | push master（#69/#47 合并） | 268 | `test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s` |
| `48863635903` | `cb88315` | pull_request（本 PR #63 最终 head） | 268 | `test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.47s` |

CI 三个 target：主二进制 harness 268 条；两个 example（`shot.rs`、`spike_eframe.rs`）各 0 条；`tests/` 下无 integration `.rs` 用例。

### 3.3 用例名集合 diff（本机 268 ↔ CI `48863635903` 268）

| 类别 | 条数 | 用例 |
|---|---|---|
| 只在本机出现（only-local） | 0 | — |
| 只在 CI 出现（only-CI） | 0 | — |
| 同名不同 cfg 门 | 0 | — |

结论：**当前树本机与 CI 计数一致（268/0），用例名集合完全相同，0 ignored、0 filtered。** `c9c4540` 基线快照本机与 CI 同为 258/0、名单一致（§3.4）。

### 3.4 相邻 CI run 计数时间线（最近一批 completed/success）

| run | head | event | 用例数 | passed/failed | 备注 |
|---|---|---|---|---|---|
| `48802390857` | `5998bb4` | pull_request（#10） | 251 | 251/0 | |
| `48802770810` | `3406ca7` | push master（#13 合并） | 253 | 253/0 | |
| `48806000322` | `552a3b1` | pull_request（#10） | 255 | 255/0 | |
| `48807305216` | `f447cbc` | pull_request（#53） | 256 | 256/0 | |
| `48808354906` | `e77350b` | pull_request（#10） | 255 | 255/0 | |
| `48809800454` | `126684b` | pull_request（#53） | 256 | 256/0 | |
| `48811211553` | `489c99e` | push master（#10 合并） | 255 | 255/0 | |
| `48812309196` | `c724a9d` | pull_request（#53） | 258 | 258/0 | |
| `48815003225` | `90dbc54` | pull_request（#53） | 258 | 258/0 | |
| `48818530907` | `c9c4540` | push master（#59 合并） | 258 | 258/0 | 与本机同 head |
| `48821144474` | `5079ff6` | pull_request（#40） | 258 | 258/0 | |
| `48824781237` | `e2fc0dc` | pull_request（#63） | 258 | 258/0 | 本 PR 旧 head（`c9c4540` 基线树） |
| `48843301034` | `e68dbb0` | push master（#65/#48 合并） | 262 | 262/0 | 中间快照 |
| `48850903320` | `86174c2` | push master（#67/#49 合并） | 263 | 263/0 | 中间快照 |
| `48862450538` | `ec37034` | push master（#69/#47 合并） | 268 | 268/0 | 当前 master head |
| `48863635903` | `cb88315` | pull_request（#63） | 268 | 268/0 | 本 PR 最终 head |

计数随已合并 PR 的用例增加而单调上升（#10、#13、#53/#59、#48、#49）；**本窗口内同一 head 未出现无法解释的 ±1 漂移**。

作为对照，把当前本机 268 与更早的 master run `48811211553`（head `489c99e`，255）比对：该旧 head 早于后续模块路径重构，用例全路径已调整，名字级 diff 存在路径错位，不能作为干净的两侧一致性信号；计数差 13 条均为 `489c99e` 之后各单合入的增量用例（#53/#59 崩溃诊断、#48 保存路径、#50 快照、#49 色板提示、#47 预览工具栏/托盘档位），不是环境漂移。两侧一致性以同一 head 的 §3.2 / §3.3 diff 为准。

## 4. 可疑因素排查结论

| 怀疑方向 | 排查结果 | 结论 |
|---|---|---|
| `#[cfg(target_os)]` / `#[cfg(target_family)]` 条件编译 | `src/` 内除 `#[cfg(test)]` 外**没有任何** cfg 门；CI 与本机同为 Windows target | 不构成两侧用例集合差异 |
| `#[ignore]` 显式跳过 | 全仓无 `#[ignore]` 用例 | 无静默跳过 |
| `#[cfg(debug_assertions)]` / feature 门 | 全仓无此类门；`Cargo.toml` 无 optional feature | 不构成差异 |
| 环境变量门控（`RUST_TEST_THREADS` / `FSC_RS_*`） | 用例注册（发现）不依赖环境变量；`FSC_RS_*` 仅影响运行期行为，不改用例名单 | 不影响计数 |
| `--all-targets` vs 默认 target 口径 | 当前树无 examples 用例、无 integration `.rs` 用例，两种口径均为 268（`c9c4540` 基线对照为 258） | 当前一致；若未来 `examples/`、`tests/` 加入 `.rs` 用例，默认口径会漏计，须以 `--all-targets` 为准 |
| 顺序 / 时序 / 并行度敏感 | 用例间无共享时序假设；失败只会表现为 `failed`，不会改变 `running N tests` 计数 | 计数漂移不能由时序敏感解释 |

### 4.1 环境敏感用例清单（风险点，本次未跳过、未改造）

下列用例依赖当前会话桌面或系统字体；它们在本机与 `windows-latest` runner 上均通过。断言口径刻意不依赖桌面像素值：

| 用例 | 依赖环境 | 断言口径 | 失败形态 |
|---|---|---|---|
| `capture::freeze::tests::freeze_produces_valid_bitmap` | 当前会话桌面可截屏 | 缓冲尺寸、位指针非空、步长正确；不断言像素 | 无会话桌面时 `grab` 失败 → 用例**失败（可见）**，不会静默从名单消失 |
| `capture::freeze::tests::pixel_reads_are_in_bounds` | 同上 | 边角 / 中心点读取不越界 | 同上 |
| `capture::freeze::tests::repeated_freeze_succeeds` | 同上 | 两次连续 `grab` 均成功 | 同上 |
| `capture::hit::tests::pick_desktop_produces_item` | 桌面可命中 | 句柄非空、矩形非退化 | 同上 |
| `editor::raster::tests::font_families_lists_installed_faces_sorted` | 系统已装 Tahoma | 枚举非空、含 Tahoma、有序 | 精简镜像缺字体 → **失败（可见）** |
| `editor::raster::tests::font_by_name_resolves_tahoma_and_rejects_garbage` | 同上 | Tahoma 可解析；垃圾名返回 `None` | 同上 |
| `editor::raster::tests::measure_is_zero_for_empty_and_grows_with_text` | 同上 | 无字体时提前返回；有字体时宽度单调增长 | 低风险 |
| `editor::host::host_ui::tests::cjk_probe_chars_have_nonempty_outlines_in_system_fonts` | 系统 CJK 字体可读 | 至少加载一个、轮廓 bounds 非空 | 精简镜像缺 CJK 字体 → **失败（可见）** |
| `editor::host::host_ui::tests::cjk_faces_are_in_the_built_fallback_chain` | 同上 | 回退链含 CJK 面、条目均可解析 | 同上 |

其余用例为纯数据 / 几何 / 状态机 / headless egui galley 计算，不依赖桌面、字体或会话状态。

## 5. 结论

1. **当前树本机与 CI 计数一致：268 passed / 0 failed，用例名集合完全相同，0 ignored、0 filtered。** 现状证据可复核：本机实跑结果行见 §3.1；本 PR 最终 head run `48863635903`（head `cb88315`，pull_request）日志 `running 268 tests` / `268 passed; 0 failed`，与本机名单 diff 为 only-local 0 / only-CI 0（§3.2、§3.3、§3.4）；master head run `48862450538`（head `ec37034`，push）同为 268/0。中间快照 `86174c2` 为 263/0（run `48850903320`）、`e68dbb0` 为 262/0（run `48843301034`）；诊断基线 `c9c4540` 快照本机与 CI 同为 258/0（run `48818530907`、`48824781237`）。
2. #43 记录的 220 vs 221 **历史成因未定位，不作断言**：当时两侧比对对应的 head（本机 `edcf0c5`、PR #36 CI run 1 head `5fe12ad`、run 3 head `6278c9a`）均未保留当时用例名单，现已不可重建，因此无法证实 +1 究竟来自新增用例、口径差异还是环境差异。issue 复核仅排除了「多出的一条是 #27 新增测试」这一猜测（`fe84f66` 不是 `6278c9a` 的祖先）。在当前树上，条件编译、`#[ignore]`、feature/debug_assertions 门、环境变量门控、`--all-targets` 口径差异均已逐项排除（§4）。
3. 未发现需要跳过或改造的用例；本次**未新增 `#[ignore]`，未改测试语义**。环境敏感用例已在 §4.1 登记为风险点：它们在缺桌面 / 缺字体的镜像上会显式失败，而不会静默消失。
4. 计数漂移若重现，先跑守护脚本 `scripts/test-parity.ps1`（见 §6），按 `ONLY-LOCAL` / `ONLY-CI` 名单定位具体用例，再判断是条件编译、目标口径还是环境敏感导致。

## 6. 守护脚本

`scripts/test-parity.ps1`：本机 `--all-targets --list` 名单与最近一次（或指定）CI run 日志计数 / 名单比对，输出 `PARITY PASS` / `PARITY FAIL`。不新增任何 cargo 依赖，只调用 cargo 与 gh CLI。

```powershell
# 默认：比对当前 HEAD 匹配的最近 success run
pwsh -File scripts/test-parity.ps1

# 指定 run
pwsh -File scripts/test-parity.ps1 -CiRunId 48818530907

# 只比对计数，不比对用例名集合
pwsh -File scripts/test-parity.ps1 -CountOnly

# CI 门禁模式（.github/workflows/ci.yml）：比对当前产物清单与最近一次 master 绿 run 的 test-case-list，只允许新增、不允许静默减少
pwsh -File scripts/test-parity.ps1 -CurrentListPath test-case-list.txt -BaseListPath base-list/test-case-list.txt -AllowAdditions
```

退出码：`0` = 一致（PASS）；`1` = 不一致（FAIL，附差异名单）；`2` = 环境 / 工具错误（cargo 或 gh 不可用、无可用 run）。

### 6.1 已知前提与后续项（follow-up，本 PR 不改码、不开重复单）

- **N3（ignored 口径潜在假性差）**：本机 `--list` 输出不标注 ignored 状态，而 CI `running N tests` 不含 `#[ignore]` 用例；本仓当前无 ignore 用例（已核）。未来新增 ignore 时本地侧会多列一条，需在脚本剔除或在比对口径中注明该前提。
- **N4（日志格式依赖与容错边界）**：CI 三条正则按 `job<TAB>step<TAB>timestamp<TAB>…` 列结构宽松匹配；GitHub 日志列格式若变更，解析会得到空名单并 FAIL（方向安全，不会误报 PASS），届时需按新格式调整正则。
- **N5（守护脚本无自动化自测）**：脚本未纳入 cargo 测试，也未见 pwsh 单测，当前靠手动实跑验证。后续把 parity 挂进 CI 门禁时，补固定样例日志串 → PASS / FAIL / ERROR 三态自测。

## 7. 复现命令汇总

```powershell
# 0. 环境
$env:RUSTC_WRAPPER=''; $env:CARGO_INCREMENTAL='0'
$env:CARGO_TARGET_DIR='<独立目录>'

# 1. 本机清单与实跑
cargo test --offline --all-targets -- --list
cargo test --offline --all-targets

# 2. CI 最近 runs 与日志
gh run list --workflow ci.yml --limit 10
gh run view <run-id> --log

# 3. 一致性守护
pwsh -File scripts/test-parity.ps1
```
