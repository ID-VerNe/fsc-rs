<!-- pipeline:begin -->
# 管线契约（PIPE-GOV-004）

- 规范位置：`PIPELINE_HOME` 或规范 URL（PIPE-GOV-005）
- 本仓库等级：`L1`
- `SPEC_VERSION`：`1.2.2`

## 三条红线

1. 先开 issue 再动手（PIPE-ISSUE-001）。
2. 一 issue 一 PR，且由独立 Reviewer 评审（PIPE-PR-001、PIPE-ROLE-003）。
3. 回签通过才能关单（PIPE-MERGE-005、PIPE-MERGE-006）。

## 检查命令

- `pipeline-check.ps1`
- `new-worktree.ps1`
- `prune-worktrees.ps1`
- `pipeline-audit.ps1`

规则正文见 PIPELINE.md，本块不放条文。
<!-- pipeline:end -->

## 提交约定

- 证据/杂务类 PR 正文使用 `docs/evidence-pr-template.md` 的七段固定标题（PIPE-PR-002）。
- commit type 与 PR 标题 type 必须一致（PIPE-IMPL-001、PIPE-PR-010）；本机校验：`pwsh -File scripts/check-pr-format.ps1 -BodyFile <f> -Title "<t>"`。
- 台账证据写入 `evidence/EVIDENCE.d/<issue>.md`；`evidence/EVIDENCE.md` 是脚本生成物，禁止手改（PIPE-EVID-003）。
- 新增 / 补登台账后必须跑 `pwsh -File scripts/update-evidence-index.ps1` 刷新索引；脚本幂等，连跑两次内容不变。
- 台账行记代码 head SHA + PR 号；CI run 号只写 PR 正文 / SUMMARY，不在台账里对齐，避免为追 run 号反复触发 CI。

## 验证批处理

- 验证按“UI 会话 / 配置”分组，不按 issue 逐单启动；一次 release 构建、一次启动应覆盖同一窗口、同一配置下的一组 issue。
- 同一桌面只允许串行执行前台 E2E；不得并发抢焦点、抢截图。批量只共享环境，不共享会被前一项污染的状态。
- 推荐分组：保存/关闭/复制主路径；Draw 坐标/重选/手柄；UI 设置/语言/图标档位/托盘/热键；CI/台账类走 CI 与门禁，不占真机；闲置闪退单独会话或第二桌面。
- 每个 issue 必须有独立断言与证据映射；批量运行不能替代单 issue 证据。需要重启、切换语言、icon size 或独立 profile 的项，使用独立配置或独立会话。
- 批量中 FAIL 的项拆出单独复现，再按 issue → worktree → plan → PR → 独立评审修复；PASS 才允许 close。

## 本地检查

提交 PR 前建议在本地运行与 CI 一致的最小门禁：

- 格式检查：`cargo fmt --all -- --check`
- Lint 检查：`cargo clippy --all-targets`（deny 级 `rustc` / `clippy::correctness` 告警会直接失败；历史 warn 级告警在 #75 清零后将升级为 `-- -D warnings`）
- 全目标测试：`cargo test --all-targets`
