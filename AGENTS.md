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
