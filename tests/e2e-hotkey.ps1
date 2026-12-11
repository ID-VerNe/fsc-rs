# End-to-end hotkey dispatch test (issue #16).
#
# Drives the REAL global-hotkey path: launch fsc-rs.exe -> SendInput the
# registered combo -> assert the matching overlay window exists -> simulate
# the selection -> assert the preview PNG was written with a usable size.
#
# Covers three entries that must behave identically:
#   1. Alt+Shift+A        -> window/object overlay  (class FSCaptureWindowOverlay, title FSCaptureWindow)
#   2. Ctrl+Alt+Shift+A   -> scrolling overlay      (class FSCaptureScrollOverlay,  title FSCaptureScroll)
#   3. Main-panel button  -> posts WM_USER_FSC_PANEL (0x8002) with the same cmd the
#                            hotkey resolves to; asserts the same overlay appears.
#
# ---------------------------------------------------------------------------
# RUN PREREQUISITES (read before running; this script is NOT run by the Implementer)
#   * PowerShell 7, launched with:
#       powershell -NoProfile -ExecutionPolicy Bypass -File e2e-hotkey.ps1
#   * Single instance: the script first kills any running fsc-rs process, so do
#     not run it alongside another copy (global hotkeys are session-unique).
#   * DPI: the script sets PerMonitor-V2 awareness; coordinates are physical px.
#   * No other app must own Alt+Shift+A / Ctrl+Alt+Shift+A (else RegisterHotKey
#     fails and the overlay never appears -- check the stderr slot table).
#   * Run serially on a single desktop; do not run this and other e2e-*.ps1 at
#     the same time. The exe path defaults to target\debug; pass -Release to use
#     target\release.
#   * A scrollable target (Notepad / Explorer / browser) is opened by the
#     script for the picker to select.
# ---------------------------------------------------------------------------

param(
    [string]$Exe = "$PSScriptRoot\..\target\debug\fsc-rs.exe",
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
if ($Release) { $Exe = "$PSScriptRoot\..\target\release\fsc-rs.exe" }

$outDir = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$script:OutPng = Join-Path $outDir 'hotkey.png'
$env:FSC_RS_OUT = $script:OutPng

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class HK {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [DllImport("user32.dll")] public static extern IntPtr FindWindowA(string cls, string title);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte sc, uint flags, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, IntPtr e, IntPtr extra);
  [DllImport("user32.dll")] public static extern bool PostMessageA(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
  public const uint KD = 0x0008, KU = 0x0010, LD = 0x0002, LU = 0x0004;
  public const byte VK_MENU = 0x12, VK_CONTROL = 0x11, VK_SHIFT = 0x10, VK_A = 0x41;
  public struct RECT { public int left, top, right, bottom; }
  public static string Title(IntPtr h) {
    int n = GetWindowTextLengthW(h); if (n == 0) return "";
    StringBuilder sb = new StringBuilder(n + 1); GetWindowTextW(h, sb, n + 1); return sb.ToString();
  }
}
'@
[HK]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

# WM_USER_FSC_PANEL: shell routes a panel button click to dispatch_mode.
$WM_USER_FSC_PANEL = 0x8002
# main_panel.rs TOOLBAR indices (0-based) for the two buttons under test.
$IDX_WINDOW_OBJECT = 2
$IDX_SCROLLING     = 6

function Fail($msg) { Write-Host "FAIL: $msg"; exit 1 }

# --- 0. single instance: kill any prior fsc-rs ---------------------------
Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

# --- helper: poll for a top-level window by class (and optional title) ----
function Wait-Overlay([string]$Class, [string]$Title, [int]$TimeoutMs = 4000) {
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
    $h = [HK]::FindWindowA($Class, $null)
    if ($h -ne [IntPtr]::Zero -and [HK]::IsWindowVisible($h)) {
      if ([string]::IsNullOrEmpty($Title) -or [HK]::Title($h) -eq $Title) { return $h }
    }
    Start-Sleep -Milliseconds 30
  }
  return [IntPtr]::Zero
}

function Send-Hotkey([byte[]]$Modifiers, [byte]$Vk) {
  foreach ($m in $Modifiers) { [HK]::keybd_event($m, 0, [HK]::KD, [IntPtr]::Zero) }
  [HK]::keybd_event($Vk, 0x1E, [HK]::KD, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 60
  [HK]::keybd_event($Vk, 0x1E, [HK]::KU, [IntPtr]::Zero)
  for ($i = $Modifiers.Count - 1; $i -ge 0; $i--) {
    [HK]::keybd_event($Modifiers[$i], 0, [HK]::KU, [IntPtr]::Zero)
  }
}

function Click-Point([int]$x, [int]$y) {
  [HK]::SetCursorPos($x, $y) | Out-Null
  Start-Sleep -Milliseconds 60
  [HK]::mouse_event([HK]::LD, 0, 0, [IntPtr]::Zero, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 60
  [HK]::mouse_event([HK]::LU, 0, 0, [IntPtr]::Zero, [IntPtr]::Zero)
}

function Wait-Png([int]$TimeoutMs = 4000) {
  if (Test-Path $script:OutPng) { Remove-Item $script:OutPng -Force }
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
    if (Test-Path $script:OutPng) { return $true }
    Start-Sleep -Milliseconds 30
  }
  return $false
}

function Assert-Png([string]$label) {
  if (-not (Test-Path $script:OutPng)) { Fail "$label : no preview PNG written" }
  $bytes = [System.IO.File]::ReadAllBytes($script:OutPng)
  if ($bytes.Length -lt 64) { Fail "$label : PNG too small ($($bytes.Length) bytes)" }
  $w = $bytes[16] * 16777216 + $bytes[17] * 65536 + $bytes[18] * 256 + $bytes[19]
  $h = $bytes[20] * 16777216 + $bytes[21] * 65536 + $bytes[22] * 256 + $bytes[23]
  if ($w -le 0 -or $h -le 0) { Fail "$label : bad PNG dimensions ${w}x${h}" }
  $nonBlack = 0
  for ($i = 0; $i -lt [Math]::Min($bytes.Length, 100000); $i += 4) {
    if ($bytes[$i] -gt 8 -or $bytes[$i+1] -gt 8 -or $bytes[$i+2] -gt 8) { $nonBlack++ }
  }
  if ($nonBlack -lt 100) { Fail "$label : output looks black" }
  Write-Host ("{0} : PNG {1}x{2} ({3} bytes, {4} non-black px)" -f $label, $w, $h, $bytes.Length, $nonBlack)
}

# --- launch the app -------------------------------------------------------
if (-not (Test-Path $Exe)) { Fail "exe not found: $Exe" }
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $Exe
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.RedirectStandardOutput = $true
$proc = [System.Diagnostics.Process]::Start($psi)
$stderrTask = $proc.StandardError.ReadToEndAsync()
Start-Sleep -Milliseconds 1200   # let RegisterHotKey finish

# Open a scrollable picker target (Notepad).
Start-Process notepad.exe -WindowStyle Normal
Start-Sleep -Milliseconds 1200
$np = Get-Process notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $np) { Fail "notepad did not open a window" }
$target = $np.MainWindowHandle
$tr = New-Object HK+RECT
[HK]::GetWindowRect($target, [ref]$tr) | Out-Null
$tx = [int](($tr.left + $tr.right) / 2)
$ty = [int](($tr.top + $tr.bottom) / 2)

try {
  # --- Case 1: Alt+Shift+A -> window/object overlay -----------------------
  Write-Host "=== Case 1: Alt+Shift+A (window/object) ==="
  Send-Hotkey @([HK]::VK_MENU, [HK]::VK_SHIFT) ([HK]::VK_A)
  $ov = Wait-Overlay 'FSCaptureWindowOverlay' 'FSCaptureWindow'
  if ($ov -eq [IntPtr]::Zero) { Fail "window/object overlay did not appear for Alt+Shift+A" }
  Write-Host "window/object overlay hwnd=$ov"
  # Accept: click the target window under the picker.
  Click-Point $tx $ty
  if (-not (Wait-Png)) { Fail "window/object capture wrote no PNG after click" }
  Assert-Png 'case-1 window/object'

  # --- Case 2: Ctrl+Alt+Shift+A -> scrolling overlay ---------------------
  Write-Host "=== Case 2: Ctrl+Alt+Shift+A (scrolling) ==="
  Send-Hotkey @([HK]::VK_CONTROL, [HK]::VK_MENU, [HK]::VK_SHIFT) ([HK]::VK_A)
  $ov = Wait-Overlay 'FSCaptureScrollOverlay' 'FSCaptureScroll'
  if ($ov -eq [IntPtr]::Zero) { Fail "scrolling overlay did not appear for Ctrl+Alt+Shift+A" }
  Write-Host "scrolling overlay hwnd=$ov"
  Click-Point $tx $ty
  if (-not (Wait-Png)) { Fail "scrolling capture wrote no PNG after click" }
  Assert-Png 'case-2 scrolling'

  # --- Case 3: main-panel button entry must match the hotkey -------------
  # The panel posts WM_USER_FSC_PANEL with the cmd id; dispatch_mode resolves
  # it to the same overlay as the hotkey. Find the panel and click the
  # window/object button (toolbar index $IDX_WINDOW_OBJECT).
  Write-Host "=== Case 3: main-panel button (window/object) ==="
  $panel = [HK]::FindWindowA('FSCaptureMainPanel', $null)
  if ($panel -eq [IntPtr]::Zero) { Fail "main panel window not found" }
  $pr = New-Object HK+RECT
  [HK]::GetWindowRect($panel, [ref]$pr) | Out-Null
  $btnW = 23; $gap = 2; $left = 5; $top = 26
  $bx = $pr.left + $left + $IDX_WINDOW_OBJECT * ($btnW + $gap) + [int]($btnW / 2)
  $by = $pr.top + $top + [int]($btnW / 2)
  Click-Point $bx $by
  $ov = Wait-Overlay 'FSCaptureWindowOverlay' 'FSCaptureWindow'
  if ($ov -eq [IntPtr]::Zero) { Fail "panel window/object button did not open the same overlay" }
  Write-Host "panel button opened window/object overlay hwnd=$ov"
  Click-Point $tx $ty
  if (-not (Wait-Png)) { Fail "panel-button capture wrote no PNG after click" }
  Assert-Png 'case-3 panel button'

  Write-Host "RESULT: PASS"
}
finally {
  if ($proc -and -not $proc.HasExited) { $proc.Kill() }
  Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
  Start-Sleep -Milliseconds 200
  $err = $stderrTask.Result
  if ($err) { Write-Host "--- app stderr ---"; Write-Host $err }
}
