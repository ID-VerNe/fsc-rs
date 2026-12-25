#Requires -Version 7.0

<#
.SYNOPSIS
    资产 / 隐私门检查（PIPE-CI-005）：拒绝二进制/签名/日志/截图、超大文件与隐私模式命中。
.DESCRIPTION
    检查对象默认是 git 已跟踪文件（CI 以 `-All` 显式指定；pre-commit 可用 `-Staged`）。
    拒绝清单：
      - 扩展名：.apk .exe .keystore .jks .aab
      - 日志：*.log
      - 截图：*.png *.jpg *.jpeg *.bmp；允许清单 docs/img/**、assets/**
      - 单文件 > 512 KiB
      - 内容命中：手机号、车牌、非白名单域名/URL、群号模式
    域名白名单（$urlWhitelist）：github.com、gitee.com、localhost、127.0.0.1、
    example.com、w3.org、raw.githubusercontent.com。新增白名单条目须在本段登记理由与日期。
.PARAMETER All
    检查全部已跟踪文件（CI 使用）。
.PARAMETER Staged
    只检查暂存区（pre-commit 调用）。
.PARAMETER Quiet
    减少非违规输出。
#>
param(
    [switch]$All,
    [switch]$Staged,
    [switch]$Quiet
)

$ErrorActionPreference = 'Stop'

$maxBytes = 512 * 1024
$hardExt = @('apk', 'exe', 'keystore', 'jks', 'aab')
$logExt  = @('log')
$shotExt = @('png', 'jpg', 'jpeg', 'bmp')
# 截图类允许清单（路径前缀，仓库相对路径，正斜杠）
$shotAllow = @('docs/img/', 'assets/')

# 前后须为非字母数字边界：避免把 Cargo.lock 校验和中的连续数字段误判为手机号。
$phoneRegex = '(?<![A-Za-z0-9])1[3-9]\d{9}(?![A-Za-z0-9])'
$plateRegex = '[京津沪渝冀豫云辽黑湘皖鲁新苏浙赣鄂桂甘晋蒙陕吉闽贵粤青藏川宁琼][A-Z][A-Z0-9]{5}'
# URL 提取后按 host 比对白名单，避免把仓库自身引用的托管域名误判为隐私泄露。
$urlRegex = "https?://[^\s`"'<>]+"
$groupRegex = '(?:群号|QQ群|qq群|QQ群号|group\s*id)\s*[:：]?\s*\d{5,12}'
$urlWhitelist = @(
    'github.com',
    'gitee.com',
    'localhost',
    '127.0.0.1',
    'example.com',
    'w3.org',
    'raw.githubusercontent.com'
)

function Test-AllowedUrl {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RawUrl,
        [Parameter(Mandatory = $true)]
        [string[]]$Whitelist
    )
    $trimmed = $RawUrl.TrimEnd('.', ',', ';', ')', ']', ':', '。', '，', '）')
    [System.Uri]$uri = $null
    if (-not [System.Uri]::TryCreate($trimmed, [System.UriKind]::Absolute, [ref]$uri)) {
        return $false
    }
    if ($uri.Scheme -ne 'http' -and $uri.Scheme -ne 'https') {
        return $false
    }
    if (-not [string]::IsNullOrEmpty($uri.UserInfo)) {
        return $false
    }
    $hostName = $uri.DnsSafeHost.ToLowerInvariant().TrimEnd('.')
    if ([string]::IsNullOrWhiteSpace($hostName)) {
        return $false
    }
    foreach ($entry in $Whitelist) {
        $wl = $entry.ToLowerInvariant().TrimEnd('.')
        if ($hostName -eq $wl) {
            return $true
        }
        [System.Net.IPAddress]$ip = $null
        $isIp = [System.Net.IPAddress]::TryParse($wl, [ref]$ip)
        if (-not $isIp -and $wl.Contains('.') -and $hostName.EndsWith(".$wl")) {
            return $true
        }
    }
    return $false
}

$repoRoot = (& git rev-parse --show-toplevel).Trim()
Push-Location -LiteralPath $repoRoot
try {
    if ($Staged) {
        $files = @(& git diff --cached --name-only 2>$null)
    }
    else {
        # CI 与本机默认都按已跟踪文件检查，避免把本地未跟踪的构建/临时产物误判。
        $files = @(& git ls-files 2>$null)
    }
}
finally {
    Pop-Location
}

$violations = 0

if (-not $Quiet) {
    Write-Output "待检文件: $(@($files).Count) 个；仓库: $repoRoot"
}

foreach ($rel in $files) {
    $rel = $rel.Trim()
    if (-not $rel) { continue }
    $full = Join-Path $repoRoot $rel
    if (-not (Test-Path -LiteralPath $full)) { continue }

    $relFwd = $rel -replace '\\', '/'
    $ext = [System.IO.Path]::GetExtension($relFwd).TrimStart('.').ToLowerInvariant()
    $item = Get-Item -LiteralPath $full -Force

    # 扩展名硬拒绝
    if ($ext -in $hardExt) {
        Write-Output "POLICY: ${rel}: 拒绝二进制/签名类文件（.$ext）"
        $violations++
        continue
    }
    if ($ext -in $logExt) {
        Write-Output "POLICY: ${rel}: 拒绝日志文件（*.log）"
        $violations++
        continue
    }

    # 截图类：允许清单外拒绝
    if ($ext -in $shotExt) {
        $allowed = $false
        foreach ($prefix in $shotAllow) {
            if ($relFwd.StartsWith($prefix)) { $allowed = $true; break }
        }
        if (-not $allowed) {
            Write-Output "POLICY: ${rel}: 拒绝截图类文件（.$ext）；仅 docs/img/**、assets/** 放行"
            $violations++
            continue
        }
    }

    # 体积上限 512 KiB
    if ($item.Length -gt $maxBytes) {
        $sizeKiB = [math]::Round($item.Length / 1024, 1)
        Write-Output "POLICY: ${rel}: 单文件 $sizeKiB KiB，超过 512 KiB 上限"
        $violations++
        continue
    }

    # 内容隐私扫描：先按二进制特征跳过（首 4KB 含 NUL 视为二进制）
    $bytes = [System.IO.File]::ReadAllBytes($full)
    $hasNull = $false
    $scanLen = [math]::Min($bytes.Count, 4096)
    for ($i = 0; $i -lt $scanLen; $i++) {
        if ($bytes[$i] -eq 0) { $hasNull = $true; break }
    }
    if ($hasNull) { continue }

    $text = [System.Text.Encoding]::UTF8.GetString($bytes)

    if ($text -match $phoneRegex) {
        Write-Output "POLICY: ${rel}: 内容命中手机号模式"
        $violations++
    }
    if ($text -match $plateRegex) {
        Write-Output "POLICY: ${rel}: 内容命中车牌模式"
        $violations++
    }
    foreach ($m in [regex]::Matches($text, $urlRegex)) {
        $url = $m.Value.TrimEnd('.', ',', ';', ')', ']', ':', '。', '，', '）')
        if (-not (Test-AllowedUrl -RawUrl $url -Whitelist $urlWhitelist)) {
            Write-Output "POLICY: ${rel}: 内容命中非白名单域名: $url"
            $violations++
            break
        }
    }
    if ($text -match $groupRegex) {
        Write-Output "POLICY: ${rel}: 内容命中群号模式"
        $violations++
    }
}

if ($violations -gt 0) {
    Write-Output "检查结束: $violations 条违规。"
    exit 1
}
if (-not $Quiet) {
    Write-Output "检查结束: 未发现违规。"
}
exit 0
