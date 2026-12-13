#Requires -Version 7.0

<#
.SYNOPSIS
    本机 ↔ CI 测试计数一致性守护（issue #43）。

.DESCRIPTION
    以 CI 实际口径 `cargo test --offline --all-targets -- --list` 在本机导出用例名清单，
    与最近一次（或 -CiRunId 指定）CI run 日志里的 `running N tests` 及逐条用例名比对，
    输出 PARITY PASS / PARITY FAIL 与差异清单。

    不新增任何 cargo 依赖；只调用 cargo 与 gh CLI。

    已知前提 / 边界（follow-up 见 docs/ci/test-count-parity.md §6.1）：
    - ignored 口径：本机 `--list` 不标注 ignored 状态，CI `running N tests` 不含
      `#[ignore]` 用例；本仓当前无 ignore。未来新增 ignore 时本地侧会多列一条，
      需在此剔除或注明口径。
    - 日志格式依赖：CI 正则按 `job<TAB>step<TAB>timestamp<TAB>…` 列结构宽松匹配；
      GitHub 日志列格式若变更，解析会得到空名单并 FAIL（方向安全，不会误报 PASS）。

.PARAMETER CiRunId
    指定要比对的 CI run id；缺省取最近一次 completed/success 且 head 与当前 HEAD 匹配的
    run；无匹配时回退到最近一次 completed/success run 并打印告警。

.PARAMETER CountOnly
    只比对计数，不比对用例名集合（默认计数与名单都必须一致）。

.EXAMPLE
    pwsh -File scripts/test-parity.ps1
    pwsh -File scripts/test-parity.ps1 -CiRunId 48818530907
    pwsh -File scripts/test-parity.ps1 -CountOnly
#>

[CmdletBinding()]
param(
    [string]$CiRunId,
    [string]$BaseListPath,
    [string]$CurrentListPath,
    [switch]$AllowAdditions,
    [switch]$CountOnly
)

$ErrorActionPreference = 'Stop'

# 直连，避开代理间歇 TLS flap（与仓库排查环境约定一致）。
Remove-Item Env:HTTP_PROXY -ErrorAction SilentlyContinue
Remove-Item Env:HTTPS_PROXY -ErrorAction SilentlyContinue
Remove-Item Env:ALL_PROXY -ErrorAction SilentlyContinue

$repoRoot = Split-Path $PSScriptRoot -Parent
Set-Location $repoRoot

function Fail-Tool([string]$msg) {
    Write-Output "PARITY ERROR: $msg"
    exit 2
}

# --- 1. 本机/当前清单（与 CI 同一口径 --all-targets） -------------------------
$localNames = New-Object System.Collections.Generic.List[string]
$rxList = [regex]'^(\S+): test$'
if ($CurrentListPath) {
    if (-not (Test-Path -LiteralPath $CurrentListPath)) { Fail-Tool "找不到 CurrentListPath: $CurrentListPath" }
    foreach ($line in (Get-Content -LiteralPath $CurrentListPath)) {
        $m = $rxList.Match([string]$line)
        if ($m.Success) { $localNames.Add($m.Groups[1].Value) }
    }
} else {
    $env:RUSTC_WRAPPER = ''
    $env:CARGO_INCREMENTAL = '0'
    $localList = & cargo test --offline --all-targets -- --list 2>&1
    if ($LASTEXITCODE -ne 0) {
        Fail-Tool "cargo test --list 本机构建/列举失败（exit $LASTEXITCODE）"
    }
    foreach ($line in $localList) {
        $m = $rxList.Match([string]$line)
        if ($m.Success) { $localNames.Add($m.Groups[1].Value) }
    }
}
$localCount = $localNames.Count

# --- 2. 选取基线（显式 BaseListPath 或 CI run） -------------------------------
$ciNames = New-Object System.Collections.Generic.List[string]
$ciRunning = 0
$ciPassed = 0
$ciFailed = 0
$ciIgnored = 0
$ciFiltered = 0

if ($BaseListPath) {
    if (-not (Test-Path -LiteralPath $BaseListPath)) { Fail-Tool "找不到 BaseListPath: $BaseListPath" }
    foreach ($line in (Get-Content -LiteralPath $BaseListPath)) {
        $m = $rxList.Match([string]$line)
        if ($m.Success) { $ciNames.Add($m.Groups[1].Value) }
    }
    $ciRunning = $ciNames.Count
    $ciPassed = $ciRunning
    $CiRunId = "file:$BaseListPath"
} else {
    $gh = Get-Command gh -ErrorAction SilentlyContinue
    if (-not $gh) { Fail-Tool "找不到 gh CLI（请确认 GitHub CLI 在 PATH 中）" }

    if (-not $CiRunId) {
        $runsJson = & gh run list --workflow ci.yml --limit 20 --json databaseId,headSha,status,conclusion,event,createdAt 2>&1
        if ($LASTEXITCODE -ne 0) { Fail-Tool "gh run list 失败（exit $LASTEXITCODE）" }
        $runs = $runsJson | ConvertFrom-Json
        $localSha = (& git rev-parse HEAD).Trim()

        $matched = $runs |
            Where-Object { $_.status -eq 'completed' -and $_.conclusion -eq 'success' -and $_.headSha -eq $localSha } |
            Select-Object -First 1
        if ($matched) {
            $CiRunId = [string]$matched.databaseId
        }
        else {
            $latest = $runs |
                Where-Object { $_.status -eq 'completed' -and $_.conclusion -eq 'success' } |
                Select-Object -First 1
            if (-not $latest) { Fail-Tool "没有可比对的 completed/success CI run" }
            $CiRunId = [string]$latest.databaseId
            Write-Output "PARITY WARN: 未找到 head 匹配 $localSha 的 run，回退到最近 success run $CiRunId"
        }
    }

    $ciLog = & gh run view $CiRunId --log 2>&1
    if ($LASTEXITCODE -ne 0) { Fail-Tool "gh run view $CiRunId 取日志失败（exit $LASTEXITCODE）" }

    # --- 3. 解析 CI 日志 ------------------------------------------------------
    $rxRun = [regex]'^\S+\s+.+?\s+[\dT:\.\-Z]+\s+running (\d+) tests'
    $rxName = [regex]'^\S+\s+.+?\s+[\dT:\.\-Z]+\s+test (\S+) \.\.\.'
    $rxResult = [regex]'^\S+\s+.+?\s+[\dT:\.\-Z]+\s+test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered'

    foreach ($line in $ciLog) {
        $s = [string]$line
        $mr = $rxRun.Match($s)
        if ($mr.Success) { $ciRunning += [int]$mr.Groups[1].Value }
        $mn = $rxName.Match($s)
        if ($mn.Success) { $ciNames.Add($mn.Groups[1].Value) }
        $mt = $rxResult.Match($s)
        if ($mt.Success) {
            $ciPassed += [int]$mt.Groups[1].Value
            $ciFailed += [int]$mt.Groups[2].Value
            $ciIgnored += [int]$mt.Groups[3].Value
            $ciFiltered += [int]$mt.Groups[4].Value
        }
    }
}

# --- 4. 比对 -----------------------------------------------------------------
$localSet = [System.Collections.Generic.HashSet[string]]::new([string[]]$localNames)
$ciSet = [System.Collections.Generic.HashSet[string]]::new([string[]]$ciNames)

$onlyLocal = @($localNames | Where-Object { -not $ciSet.Contains($_) } | Sort-Object -Unique)
$onlyCi = @($ciNames | Where-Object { -not $localSet.Contains($_) } | Sort-Object -Unique)

$countMatch = $localCount -eq $ciRunning
$nameMatch = ($onlyLocal.Count -eq 0 -and $onlyCi.Count -eq 0)

Write-Output "PARITY INFO: run=$CiRunId local=$localCount ci=$ciRunning passed=$ciPassed failed=$ciFailed ignored=$ciIgnored filtered=$ciFiltered"

if ($ciFailed -gt 0) {
    Write-Output "PARITY FAIL: CI 存在 $ciFailed 条失败用例（计数一致性之外的门禁问题）"
    exit 1
}

if ($countMatch -and ($CountOnly -or $nameMatch)) {
    Write-Output "PARITY PASS: local=$localCount ci=$ciRunning run=$CiRunId"
    if (-not $CountOnly) { Write-Output "PARITY INFO: 用例名集合完全一致（$localCount 条）" }
    exit 0
}

if ($AllowAdditions -and -not $CountOnly -and $onlyCi.Count -eq 0 -and $onlyLocal.Count -gt 0) {
    Write-Output "PARITY PASS (additions only): local=$localCount base=$ciRunning (+$($onlyLocal.Count)) run=$CiRunId"
    $onlyLocal | ForEach-Object { Write-Output "  + $_" }
    exit 0
}

Write-Output "PARITY FAIL: local=$localCount ci=$ciRunning run=$CiRunId"
if (-not $countMatch) { Write-Output "PARITY DIFF-COUNT: ci - local = $($ciRunning - $localCount)" }
if (-not $CountOnly) {
    if ($onlyLocal.Count) {
        Write-Output "PARITY ONLY-LOCAL ($($onlyLocal.Count)):"
        $onlyLocal | ForEach-Object { Write-Output "  $_" }
    }
    if ($onlyCi.Count) {
        Write-Output "PARITY ONLY-CI ($($onlyCi.Count)):"
        $onlyCi | ForEach-Object { Write-Output "  $_" }
    }
}
exit 1
