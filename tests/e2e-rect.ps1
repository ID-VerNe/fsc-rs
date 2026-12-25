# End-to-end rectangle-capture test driven by real synthetic input.
#
# Starts fsc-rs.exe, sends Alt+A through SendInput (the same path a real
# key press takes: RegisterHotKey -> WM_HOTKEY), drags a rectangle with
# SendInput mouse events, releases, and reports the crop + the bench
# lines the app printed to stderr.
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File e2e-rect.ps1
#        [-Left <px>] [-Top <px>] [-W <px>] [-H <px>]

param(
    [int]$Left = 300,
    [int]$Top  = 300,
    [int]$W    = 400,
    [int]$H    = 300,
    [string]$Exe = "$PSScriptRoot\..\target\debug\fsc-rs.exe"
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms

$out = Join-Path $env:TEMP ("fsc-e2e-" + (Get-Random) + ".png")
$err = Join-Path $env:TEMP ("fsc-e2e-" + (Get-Random) + ".log")
$env:FSC_RS_OUT = $out

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class INJ {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint d, uint e, IntPtr x);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte sc, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  public const uint LD = 0x0002, LU = 0x0004, MM = 0x0001;
  public const uint KD = 0x0008, KU = 0x0010;
  public static void Aware() {
    // -4 = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2. Without this the
    // *sending* process is DPI-unaware and Windows scales its coordinates
    // by the desktop scale factor, so SetCursorPos(300,300) lands at
    // physical (375,375) on a 125% display.
    SetProcessDpiAwarenessContext(new IntPtr(-4));
  }
}
"@
[INJ]::Aware()

function Wait-File([string]$p, [int]$ms) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $ms) {
        if (Test-Path $p) { return $true }
        Start-Sleep -Milliseconds 20
    }
    return $false
}

# --- launch -------------------------------------------------------------
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $Exe
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.RedirectStandardOutput = $true
$proc = [System.Diagnostics.Process]::Start($psi)
$stderrTask = $proc.StandardError.ReadToEndAsync()
Start-Sleep -Milliseconds 1200   # let RegisterHotKey finish

# --- send Alt+A ----------------------------------------------------------
$alt = 0x12  # VK_MENU
[INJ]::keybd_event($alt, 0x38, [INJ]::KD, [IntPtr]::Zero)
[INJ]::keybd_event(0x41, 0x1E, [INJ]::KD, [IntPtr]::Zero)   # 'A'
[INJ]::keybd_event(0x41, 0x1E, [INJ]::KU, [IntPtr]::Zero)
[INJ]::keybd_event($alt, 0x38, [INJ]::KU, [IntPtr]::Zero)

Start-Sleep -Milliseconds 400   # overlay should be up now

# --- drag ----------------------------------------------------------------
[INJ]::SetCursorPos($Left, $Top) | Out-Null
Start-Sleep -Milliseconds 60
[INJ]::mouse_event([INJ]::LD, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 60
# move in steps so the rubber band actually redraws
$steps = 8
for ($i = 1; $i -le $steps; $i++) {
    $x = $Left + [int](($W * $i) / $steps)
    $y = $Top  + [int](($H * $i) / $steps)
    [INJ]::SetCursorPos($x, $y) | Out-Null
    Start-Sleep -Milliseconds 25
}
$stop = [System.Diagnostics.Stopwatch]::StartNew()
[INJ]::mouse_event([INJ]::LU, 0, 0, [IntPtr]::Zero)
$releaseMs = $stop.ElapsedMilliseconds

# Release enters State::Adjust; press Enter to accept the selection.
Start-Sleep -Milliseconds 120
$enter = 0x0D  # VK_RETURN
[INJ]::keybd_event($enter, 0x1C, [INJ]::KD, [IntPtr]::Zero)
[INJ]::keybd_event($enter, 0x1C, [INJ]::KU, [IntPtr]::Zero)

$ok = Wait-File $out 4000
$proc.Kill()
Start-Sleep -Milliseconds 200
$errText = $stderrTask.Result

Write-Host "=== e2e rectangle capture ==="
Write-Host ("requested rect : {0},{1} {2}x{3}" -f $Left, $Top, $W, $H)
Write-Host ("output written : {0}" -f $ok)
if ($ok) {
    $bytes = [System.IO.File]::ReadAllBytes($out)
    # NOTE: PowerShell variables are case-insensitive, so these must not
    # be named $w/$h -- that would clobber the -W/-H parameters.
    $pngW = $bytes[16] * 16777216 + $bytes[17] * 65536 + $bytes[18] * 256 + $bytes[19]
    $pngH = $bytes[20] * 16777216 + $bytes[21] * 65536 + $bytes[22] * 256 + $bytes[23]
    Write-Host ("png size       : {0}x{1}  ({2} bytes)" -f $pngW, $pngH, $bytes.Length)
    if ($pngW -eq ($W + 1) -and $pngH -eq ($H + 1)) {
        Write-Host "SIZE CHECK    : PASS (inclusive +1 per spec 01 section 8.4)"
    } else {
        Write-Host ("SIZE CHECK    : FAIL expected {0}x{1}" -f ($W + 1), ($H + 1))
    }
}
Write-Host "--- app stderr ---"
Write-Host $errText
if ($errText -match '\[bench\]') { Write-Host "BENCH         : captured" }