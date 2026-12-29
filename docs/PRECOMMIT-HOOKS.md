# pre-commit 资产 / 隐私门钩子（PIPE-CI-004）

## 用途

资产 / 隐私门双兜底：本地 `pre-commit` 钩子在提交阶段拦截，CI 再以
`scripts/check-assets.ps1 -All` 跑同名检查兜底；任一层失效，另一层仍能拦住入库。

- 本地钩子入口：`.githooks/pre-commit`（由 Git for Windows 的 `sh` 执行，内部调用
  `pwsh -NoProfile -File scripts/check-assets.ps1 -Staged`）。
- 检查规则与拒绝清单见 `scripts/check-assets.ps1` 顶部注释与 PIPE-CI-005。

## 启用方式

全新克隆或新 worktree 拉代码后，在仓库根目录执行一次（幂等）：

```powershell
pwsh -File scripts/enable-hooks.ps1
```

等价手工命令：

```powershell
git config core.hooksPath .githooks
```

脚本会输出当前 `core.hooksPath` 配置；已指向 `.githooks` 时跳过不覆盖，指向其它
自定义路径时不覆盖、交由 owner 手工核对。

## 关闭 / 恢复

```powershell
pwsh -File scripts/enable-hooks.ps1 -Disable
```

等价手工命令：`git config --unset core.hooksPath`。关闭后回到 Git 默认的
`.git/hooks` 目录；CI 层资产门不受影响。

## 绕过方式

个别场景确需跳过本次本地钩子检查时，可使用：

```powershell
git commit --no-verify
```

注意：

- `--no-verify` 只绕过本次提交的本地钩子，**不会**绕过 CI；推送到远端后，GitHub
  Actions 的 `build` job 仍会执行 `check-assets.ps1 -All` 兜底。
- 禁止以 `--no-verify` 常态化跳过检查；被拦问题应按 `POLICY` 提示修正。

## 适用边界

本钩子**只覆盖资产 / 隐私门**（PIPE-CI-005：二进制 / 签名 / 日志 / 截图、超大文件、
手机号 / 车牌 / 域名 / 群号模式）。它**不包含**以下门禁，这些仍只在 CI 层执行：

- `cargo fmt --all -- --check`（CI 已作为硬门禁启用；本地钩子刻意保持轻量，不挂格式化检查）；
- `cargo clippy --all-targets -- -D warnings`；
- `cargo test --all-targets`。

本仓库不引入 husky / Node 钩子链；钩子与脚本均为仓库内 PowerShell + `sh` 原生实现。

## 自检

验证钩子「违规被拦、合规放行」两侧行为（不改暂存区以外内容，结束自动清理）：

```powershell
pwsh -File scripts/test-hooks.ps1
```

断言全部通过时退出码 0；任一不符退出码 1，并打印未通过的断言。
