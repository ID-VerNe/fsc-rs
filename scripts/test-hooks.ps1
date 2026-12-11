#Requires -Version 7.0

<#
.SYNOPSIS
    pre-commit 钩子自检（PIPE-CI-004）：改坏看红 + 合规放行两侧实跑。
.DESCRIPTION
    不依赖 core.hooksPath 配置，直接调用 .githooks/pre-commit：
      1. 违规场景：暂存一个 *.log 违规文件，钩子必须非零退出并打印 POLICY 原因；
      2. 合规场景：暂存一个纯文本文件，钩子必须零退出放行。
    测试只动暂存区与临时文件，结束后自动清理，不产生入库改动。
    退出码：两侧断言全部通过为 0；任一不符为 1。
#>

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$hookPath = Join-Path $repoRoot '.githooks/pre-commit'
$scratchDir = Join-Path $repoRoot '.hook-selftest'
$violationFile = Join-Path $scratchDir 'selftest-violation.log'
$cleanFile = Join-Path $scratchDir 'selftest-clean.txt'

function Invoke-Hook {
    $output = & sh $hookPath 2>&1
    $code = $LASTEXITCODE
    return [pscustomobject]@{ Code = $code; Output = ($output | Out-String).TrimEnd() }
}

$failures = New-Object System.Collections.Generic.List[string]

Push-Location -LiteralPath $repoRoot
try {
    # 准备临时目录
    New-Item -ItemType Directory -Path $scratchDir -Force | Out-Null
    Set-Content -LiteralPath $violationFile -Value 'hook self-test: staged violation fixture' -Encoding UTF8
    Set-Content -LiteralPath $cleanFile -Value 'hook self-test: staged compliant fixture' -Encoding UTF8

    # ① 违规场景：暂存 *.log，钩子必须拦住
    Write-Output '===== 场景 1：违规暂存（期望非零退出 + POLICY 提示） ====='
    & git add -- $violationFile
    $block = Invoke-Hook
    Write-Output "hook 退出码: $($block.Code)"
    Write-Output 'hook 输出:'
    Write-Output $block.Output
    if ($block.Code -eq 0) {
        $failures.Add('违规场景未被拦住：钩子退出码为 0')
    }
    if ($block.Output -notmatch 'POLICY:') {
        $failures.Add('违规场景缺少 POLICY 原因行')
    }

    # 场景 1 结束后取消暂存违规文件，避免污染场景 2 的暂存区。
    & git reset -- -- $violationFile

    # ② 合规场景：暂存纯文本，钩子必须放行
    Write-Output ''
    Write-Output '===== 场景 2：合规暂存（期望零退出放行） ====='
    & git add -- $cleanFile
    $pass = Invoke-Hook
    Write-Output "hook 退出码: $($pass.Code)"
    Write-Output 'hook 输出:'
    Write-Output $pass.Output
    if ($pass.Code -ne 0) {
        $failures.Add('合规场景被误拦：钩子退出码非 0')
    }

    Write-Output ''
    if ($failures.Count -gt 0) {
        Write-Output "自检结果: FAIL（$($failures.Count) 条断言未通过）"
        foreach ($f in $failures) { Write-Output "  - $f" }
        exit 1
    }
    Write-Output '自检结果: PASS（违规被拦、合规放行，两侧均符合预期）'
    exit 0
}
finally {
    # 清理：取消暂存测试文件并删除临时目录，不留入库改动。
    & git reset -- -- '.hook-selftest/' 2>$null
    if (Test-Path -LiteralPath $scratchDir) {
        Remove-Item -LiteralPath $scratchDir -Recurse -Force
    }
    Pop-Location
}
