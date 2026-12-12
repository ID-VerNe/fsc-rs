#Requires -Version 7.0

<#
.SYNOPSIS
    Release 子系统 PE 头门禁（issue #77）：断言 release exe 的 OptionalHeader.Subsystem。
.DESCRIPTION
    读取 PE 头（e_lfanew + OptionalHeader.Subsystem，偏移 0x44），要求 release 二进制
    链接为 Windows GUI 子系统（Subsystem=2）；debug 构建保留 Console（Subsystem=3），
    便于开发读日志，不在本门禁覆盖范围内。
    校验失败以非零退出码返回，供 E2E preflight 判 FAIL，不允许静默跳过。
.PARAMETER Exe
    被测 exe 路径；默认 $root\target\release\fsc-rs.exe。
.PARAMETER ExpectSubsystem
    期望子系统编号；默认 2（GUI）。2=Windows GUI，3=Windows Console。
#>
param(
    [string]$Exe = '',
    [int]$ExpectSubsystem = 2
)

$ErrorActionPreference = 'Stop'

if (-not $Exe) {
    $root = (& git rev-parse --show-toplevel).Trim()
    $Exe = Join-Path $root 'target\release\fsc-rs.exe'
}

if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Output "SUBSYSTEM: exe not found: $Exe"
    exit 1
}

$bytes = [System.IO.File]::ReadAllBytes($Exe)
if ($bytes.Length -lt 0x40 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
    Write-Output 'SUBSYSTEM: 不是有效的 PE 镜像（缺 MZ 头）'
    exit 1
}

$eLfanew = [System.BitConverter]::ToUInt32($bytes, 0x3C)
if ($eLfanew -eq 0 -or $eLfanew + 24 -ge $bytes.Length) {
    Write-Output 'SUBSYSTEM: e_lfanew 非法，PE 头不可读'
    exit 1
}
if ($bytes[$eLfanew] -ne 0x50 -or $bytes[$eLfanew + 1] -ne 0x45) {
    Write-Output 'SUBSYSTEM: 缺 PE 签名'
    exit 1
}

$optHeader = $eLfanew + 24
$magic = [System.BitConverter]::ToUInt16($bytes, $optHeader)
# PE32=0x10b / PE32+=0x20b；Subsystem 在 OptionalHeader 内偏移均为 0x44。
if ($magic -ne 0x10b -and $magic -ne 0x20b) {
    Write-Output "SUBSYSTEM: OptionalHeader Magic 非法 (0x$($magic.ToString('X4')))"
    exit 1
}
$subsystem = [int][System.BitConverter]::ToUInt16($bytes, $optHeader + 0x44)

$names = @{ 2 = 'Windows GUI'; 3 = 'Windows Console' }
$name = if ($names.ContainsKey($subsystem)) { $names[$subsystem] } else { 'Unknown' }
Write-Output ("SUBSYSTEM: Subsystem={0} ({1})" -f $subsystem, $name)

if ($subsystem -ne $ExpectSubsystem) {
    Write-Output ("SUBSYSTEM: 门禁失败：期望 Subsystem={0}，实际 {1}" -f $ExpectSubsystem, $subsystem)
    exit 1
}
exit 0
