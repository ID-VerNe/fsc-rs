#Requires -Version 7.0

<#
.SYNOPSIS
    台账索引生成器（PIPE-EVID-003）：扫描 evidence/EVIDENCE.d/*.md，按 issue 号数值升序
    生成 / 覆盖 evidence/EVIDENCE.md 的索引区。

.DESCRIPTION
    - `evidence/EVIDENCE.md` 为生成物，禁止手改；新增 / 补登证据请写 `evidence/EVIDENCE.d/<issue>.md`。
    - 每个 per-issue 文件头部用 `- key: value` 记录 issue/type/status/pr/commit/run/tests；
      标题取文件首个 `# ` 行。
    - 幂等：连跑两次字节一致；不写时间戳，不依赖外部模块（PIPE-CI-002 口径的本地脚本）。

.EXAMPLE
    pwsh -File scripts/update-evidence-index.ps1
#>

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$srcDir = Join-Path $repoRoot 'evidence\EVIDENCE.d'
$outFile = Join-Path $repoRoot 'evidence\EVIDENCE.md'

function Get-Field {
    param([string[]]$Lines, [string]$Key)
    foreach ($line in $Lines) {
        $pattern = '^\s*-\s*' + [regex]::Escape($Key) + '\s*:\s*(.+?)\s*$'
        if ($line -match $pattern) { return $Matches[1] }
    }
    return '—'
}

if (-not (Test-Path -LiteralPath $srcDir)) {
    throw "台账目录不存在：$srcDir"
}

$entries = New-Object System.Collections.Generic.List[object]
foreach ($f in (Get-ChildItem -LiteralPath $srcDir -Filter '*.md' -File)) {
    $issue = 0
    if (-not [int]::TryParse($f.BaseName, [ref]$issue)) { continue }

    $lines = Get-Content -LiteralPath $f.FullName -Encoding UTF8
    $titleLine = $lines | Where-Object { $_ -match '^#\s+' } | Select-Object -First 1
    $title = if ($titleLine) { $titleLine -replace '^#\s+#?\d+\s*[-—–·]\s*', '' } else { '—' }

    $entries.Add([pscustomobject]@{
        Issue   = $issue
        Title   = $title
        Type    = Get-Field -Lines $lines -Key 'type'
        Status  = Get-Field -Lines $lines -Key 'status'
        Commit  = Get-Field -Lines $lines -Key 'commit'
        Run     = Get-Field -Lines $lines -Key 'run'
        Tests   = Get-Field -Lines $lines -Key 'tests'
        Rel     = "evidence/EVIDENCE.d/$($f.Name)"
    })
}

$sorted = @($entries | Sort-Object Issue, Rel)

$out = New-Object System.Collections.Generic.List[string]
$out.Add('# 实测台账（PIPE-EVID-003）')
$out.Add('')
$out.Add('> 本文件由 `scripts/update-evidence-index.ps1` 生成，请勿手改；新增证据请写入 `evidence/EVIDENCE.d/<issue>.md`。')
$out.Add('> 原始日志 / 截图不入库（PIPE-EVID-005），逐单台账行与证据定位见各 per-issue 文件。')
$out.Add('')
$out.Add('| issue | 标题 | 类型 | 状态 | commit | run | 测试计数 | 台账文件 |')
$out.Add('| --- | --- | --- | --- | --- | --- | --- | --- |')
foreach ($e in $sorted) {
    $out.Add("| $($e.Issue) | $($e.Title) | $($e.Type) | $($e.Status) | $($e.Commit) | $($e.Run) | $($e.Tests) | $($e.Rel) |")
}
$out.Add('')

$utf8 = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($outFile, ($out -join "`r`n"), $utf8)
Write-Output "已生成 $($sorted.Count) 条索引 -> $outFile"
