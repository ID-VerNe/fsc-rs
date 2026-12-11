# 编辑器保存路径可见性：默认另存为对话框 + 落点回显（issue #48）

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 操作系统 | Windows 本机桌面 VERENEDES14，zh-CN，DPI 96 |
| 运行时 | PowerShell 7.6.4；cargo / Rust stable（`stable-x86_64-pc-windows-msvc`） |
| 构建目标目录 | `CARGO_TARGET_DIR=C:\Users\VerNe\Desktop\fsc-rs\.worktrees\target-48`（独立目录） |
| 工作树 / 分支 | `.worktrees/wt-48`，`fix/48-save-path`，基线 `d557c40`（origin/master） |
| 编译环境变量 | `RUSTC_WRAPPER=''`、`CARGO_INCREMENTAL=0`；未跑 `cargo fmt`（#38 全仓未 rustfmt 基线） |
| 取证会话 | agent `s_000ZAB9pdDp`，subagent(parent=38459684665625346)，2026-12-11/12 |
| 离线约束 | `cargo test --offline`；未新增任何 cargo 依赖 |
| 样本次数 | 单测 1 轮基线 + 1 轮补丁后全量；改坏看红 1 轮（1 failed）→ 还原转绿；真机对话框交互 0 轮（headless 不可达） |

## 2. 被测对象

- 改动文件：`src/editor/host.rs`、`src/editor/host_ui.rs`、`src/i18n.rs`、`docs/FLAGS.md`。
- 决策层（新增，纯函数）：
  - `SaveTarget::{Direct(PathBuf), Cancelled}`。
  - `env_override(Option<&str>) -> Option<PathBuf>`：trim 后空串 / 纯空白视为未设置。
  - `resolve_save_target(env, dialog_pick) -> SaveTarget`：非空 env 覆盖优先；否则对话框选定路径；无选定 = `Cancelled`；无 temp_dir 回退。
- 执行层：`Page::request_save(&mut self)`——env 命中直存；否则 `filedialog::save_image("Screenshot.png", last_image_dir, null)`；取消 `disarm()` 关闭手势 + 状态条提示。`service_save` 成功状态走 `status.saved_to`（`{path}`），失败复用 `err.save`。
- 可见层：动作列底部状态条渲染 `self.status`。
- 明确未改：`service_save` / `consume_saved` 快照语义（#21）；`src/preview.rs` 保存链路；`src/shell.rs` 捕获出图路径；`evidence/EVIDENCE.md`（脚本生成索引）。

## 3. 方法

1. 基线：worktree 内 `cargo test --offline`，记录结果行（258 全绿）。
2. 打补丁后全量复跑 `cargo test --offline`；新增 4 条决策分支用例：
   - `resolve_save_target_env_override_wins_over_dialog_pick`：env 存在 + 对话框也有选定 → env 路径。
   - `resolve_save_target_uses_picked_path_without_env`：env 不存在 + 选定 → 选定路径。
   - `resolve_save_target_cancels_when_pick_is_none`：env 不存在 + 取消 → `Cancelled`。
   - `resolve_save_target_treats_empty_env_as_unset`：空串 / 纯空白 env 视为未设置；空 env + 选定仍落选定路径。
3. 改坏看红（PIPE-CI-002）：临时把 `resolve_save_target` 反转为「对话框选定优先于 env」，只跑决策用例；记录红输出后还原，全量复跑转绿。
4. 本地门禁：`check-pr-format.ps1`（七段标题 + 标题格式 + type/scope 一致）、`check-assets.ps1 -All`、`cargo clippy --all-targets --offline`（warn 级，对齐 CI）。
5. CI：PR #65 `pull_request` 触发 `ci` 工作流（clippy / `cargo test --all-targets` / 资产门），run 链接见第 4 节回填。
6. 人工步骤（真实对话框无法 headless 触发，留待真人回签，见第 7 节）：不设 env 弹对话框选路径 / 取消不落盘 / 设 env 直存 / 中英双语文案。

## 4. 期望与实际

### 4.1 单测

| 项 | 期望 | 实际 | 判定 |
| --- | --- | --- | --- |
| 基线 `cargo test --offline` | 与既有基线一致（258 全绿） | `test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s` | PASS |
| 补丁后 `cargo test --offline` | 258 + 新增 4 全绿 | `test result: ok. 262 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.78s` | PASS |
| 新增 4 用例 | 四分支各就其位 | `resolve_save_target_env_override_wins_over_dialog_pick ... ok`；`resolve_save_target_uses_picked_path_without_env ... ok`；`resolve_save_target_cancels_when_pick_is_none ... ok`；`resolve_save_target_treats_empty_env_as_unset ... ok` | PASS |
| 改坏看红 · 优先级反转 | env 优先用例变红 | `FAILED: resolve_save_target_env_override_wins_over_dialog_pick`；`assertion left == right failed — left: Direct("D:/picked.png")，right: Direct("C:/out/shot.png")`；`test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 258 filtered out` | 红记录成立 |
| 还原后复跑 | 全量转绿 | `262 passed; 0 failed` | PASS |
| PR 格式门禁 | 七段 + 标题 type/scope 一致 | `check-pr-format.ps1 ... PASS` | PASS |
| 资产 / 隐私门 | 无违规文件 | `检查结束: 未发现违规。`（99 个待检文件） | PASS |
| clippy（warn 级） | 不新增告警 | 退出码 0；告警行数基线 33 / 补丁后 33，既有债务未新增 | PASS |

### 4.2 CI

- CI run：https://github.com/ID-VerNe/fsc-rs/actions/runs/48835244707 （`build` job 150160113943，conclusion `success`，9m21s）。
- CI 测试原文：`running 262 tests` → `test result: ok. 262 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.64s`；examples `shot.rs` / `spike_eframe.rs` 各 `0 passed; 0 failed`；资产门 `检查结束: 未发现违规。`。
- 唯一 annotation 为 Node.js 20 deprecation（`actions/checkout@v4`，runner 强制 Node 24），既有 CI 配置提示，与本单改动无关。

## 5. 偏差

- 真机对话框与状态条目视未在本轮 headless 会话取得样本：Win32 `GetSaveFileNameW` 必须在真实桌面交互，单测只覆盖注入 env/pick 的纯决策分支；偏差口径 `未取得（n=1 单测会话，无实测 GUI 样本）`。
- `service_save` 内「无可保存内容 / 缓冲区异常」两条既有英文状态串未本地化，归 #49 文案收尾范围，本单不动。
- 预览侧 `save_png` 对空字符串 env 的处理、`shell.rs` 捕获出图 temp 回退不在本单调整范围。

## 6. 结论

- 验收口径「保存路径对用户可见」：默认对话框由用户显式选定落点；成功后动作列状态条回显实际路径（双语）；取消有可见提示。决策层与回显链路 headless 已验；目视待真人回签。
- 验收口径「不再静默落临时目录」：编辑器保存决策无 `temp_dir` 回退分支；取消 = `Cancelled` 不落盘、保持打开。纯函数分支已钉测试。
- 验收口径「与预览侧对称」：两侧均为 env 覆盖直存、否则文件对话框。
- 验收口径「`FSC_RS_OUT` 语义入文档」：`docs/FLAGS.md` 登记支持状态 / 优先级 / 缺省行为 / 回显 / 作用范围。
- 单测：262 passed / 0 failed（基线 258 + 新增 4）；改坏看红 1 failed 后还原转绿。

## 7. 未覆盖与不确定

- 真实另存为对话框弹出、所选目录落盘、覆盖提示、状态条路径长文本截断：未目视，待真人按第 3.6 节步骤回签。
- 中 / English 两套语言下 `status.saved_to` / `status.save_cancelled` 渲染无残留 `{}`、无乱码截断：i18n 契约测试已过键集对称 / 占位符一致 / 填充无残留，真实渲染待回签。
- 连续两轮「保存 → 取消 → 再保存」的关闭手势状态：`disarm` 单测覆盖标志位，页面级往返待真机。
- 物理键盘 Ctrl+S 链路沿用 #51 既有通道，本单未重复实测。

## 8. 证据清单

原始日志不入库（PIPE-EVID-005），仅记录存放路径与哈希。

| 文件 | 大小 | SHA256 | 位置 |
| --- | --- | --- | --- |
| 基线测试日志 `baseline-48.log` | 32,879 B | `FDE0C766DE6D9A26FAAD874E89B2D2894B7FC86D726D05083D0D4481DE9F4B0A` | agent 工作区 `s_000ZAB9pdDp/` |
| 补丁后测试日志 `green-48.log` | 29,316 B | `4DA86963A845B54F2305B6E9EE28DC8CC07A3749B3783EA396D429426D91E1FE` | agent 工作区 `s_000ZAB9pdDp/` |
| 改坏看红日志 `red-48.log` | 10,461 B | `FD7EC773886CD2B397AA811C7CC3A21A887B93B7F70ED9B1585632C5772D0634` | agent 工作区 `s_000ZAB9pdDp/` |
| PR 正文 `pr-body-48.md` | — | 出仓 | agent 工作区 `s_000ZAB9pdDp/` |
