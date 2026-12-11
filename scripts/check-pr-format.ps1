# check-pr-format.ps1
# 本地门禁：校验证据/杂务类 PR 正文七段标题、PR 标题格式、commit/PR 类型一致。
# 纯本地文本校验，不依赖网络（PIPE-PR-002、PIPE-PR-010、PIPE-IMPL-001）。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$BodyFile,

    [Parameter(Mandatory = $true)]
    [string]$Title,

    [Parameter(Mandatory = $false)]
    [string]$CommitSubject
)

$ErrorActionPreference = 'Stop'

$requiredHeadings = @(
    '## 问题',
    '## 改动',
    '## 测试',
    '## 证据',
    '## 影响面',
    '## 回滚',
    '## 验收对照'
)

$typePattern = 'feat|fix|docs|refactor|test|chore|infra|build|ci|perf|style|revert'

function Fail([string]$reason) {
    Write-Output "FAIL: $reason"
    exit 1
}

# ① 读取正文文件
if (-not (Test-Path -LiteralPath $BodyFile)) {
    Fail "正文文件不存在：$BodyFile"
}
$bodyLines = Get-Content -LiteralPath $BodyFile -Encoding UTF8
if (-not $bodyLines) {
    Fail "正文文件为空：$BodyFile"
}

# 提取二级标题（逐字全等，忽略首尾空白）
$headings = New-Object System.Collections.Generic.List[string]
foreach ($line in $bodyLines) {
    if ($line -match '^##\s+(.+?)\s*$') {
        $headings.Add('## ' + $Matches[1])
    }
}

# 七段标题逐字存在且顺序正确
$cursor = 0
foreach ($required in $requiredHeadings) {
    $found = $false
    for ($i = $cursor; $i -lt $headings.Count; $i++) {
        if ($headings[$i] -eq $required) {
            $cursor = $i + 1
            $found = $true
            break
        }
    }
    if (-not $found) {
        Fail "缺少段标题或顺序错误：$required"
    }
}

# ② PR 标题格式：<type>(<scope>): <改动> (#<issue>)
$titlePattern = "^($typePattern)\(([a-z0-9_-]+)\): .+ \(#(\d+)\)$"
$tm = [regex]::Match($Title, $titlePattern)
if (-not $tm.Success) {
    Fail "PR 标题格式不符：应为 <type>(<scope>): <改动> (#<issue>)，实际：$Title"
}
$titleType = $tm.Groups[1].Value
$titleScope = $tm.Groups[2].Value

# ③ 可选：commit 首行与标题的 <type>(<scope>) 前缀一致
if ($PSBoundParameters.ContainsKey('CommitSubject') -and $CommitSubject) {
    $cm = [regex]::Match($CommitSubject, "^($typePattern)\(([a-z0-9_-]+)\):")
    if (-not $cm.Success) {
        Fail "commit 首行格式不符：应为 <type>(<scope>): <改动>，实际：$CommitSubject"
    }
    if ($cm.Groups[1].Value -ne $titleType -or $cm.Groups[2].Value -ne $titleScope) {
        Fail "commit type/scope 与 PR 标题不一致：commit $($cm.Groups[1].Value)($($cm.Groups[2].Value)) vs title $titleType($titleScope)"
    }
}

Write-Output 'PASS'
exit 0
