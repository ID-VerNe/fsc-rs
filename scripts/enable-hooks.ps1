#Requires -Version 7.0

<#
.SYNOPSIS
    幂等启用 / 关闭本地 pre-commit 资产门钩子（PIPE-CI-004 本地层）。
.DESCRIPTION
    启用：把 core.hooksPath 设为 .githooks；已指向 .githooks 则跳过，指向其它值时
    不覆盖，由 owner 手工核对。关闭（-Disable）：unset core.hooksPath，回到 Git
    默认的 .git/hooks 目录。本脚本不改动 .git/hooks、CI 配置与 check-assets.ps1 规则。
.PARAMETER Repo
    目标仓库目录，默认当前目录。
.PARAMETER Disable
    关闭钩子：恢复默认 hooksPath（unset core.hooksPath）。
.EXAMPLE
    pwsh -File scripts/enable-hooks.ps1
    pwsh -File scripts/enable-hooks.ps1 -Disable
#>
param(
    [string]$Repo,
    [switch]$Disable
)

$ErrorActionPreference = 'Stop'

$repoRoot = if ($Repo) {
    Resolve-Path -LiteralPath $Repo
}
else {
    (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
}

Push-Location -LiteralPath $repoRoot
try {
    $current = (& git config --get core.hooksPath)
    if ($LASTEXITCODE -ne 0) { $current = '' }

    if ($Disable) {
        if (-not $current) {
            Write-Output "已关闭: core.hooksPath 未设置（使用默认 .git/hooks 目录），无需恢复。"
            exit 0
        }
        & git config --unset core.hooksPath
        if ($LASTEXITCODE -ne 0) {
            Write-Error "关闭失败: git config --unset core.hooksPath 退出码 $LASTEXITCODE"
            exit 1
        }
        $after = (& git config --get core.hooksPath)
        Write-Output "已关闭: core.hooksPath 已恢复默认（.git/hooks）。当前值: '$after'"
        exit 0
    }

    if ($current -eq '.githooks') {
        Write-Output "已启用: core.hooksPath = .githooks（跳过，不覆盖）。"
        exit 0
    }
    if ($current) {
        Write-Output "跳过: core.hooksPath 当前为 '$current'，未覆盖；如需改用 .githooks，请手工核对后执行 git config core.hooksPath .githooks"
        exit 0
    }

    & git config core.hooksPath .githooks
    if ($LASTEXITCODE -ne 0) {
        Write-Error "启用失败: git config core.hooksPath .githooks 退出码 $LASTEXITCODE"
        exit 1
    }
    $after = (& git config --get core.hooksPath)
    Write-Output "已启用: core.hooksPath = $after"
}
finally {
    Pop-Location
}
