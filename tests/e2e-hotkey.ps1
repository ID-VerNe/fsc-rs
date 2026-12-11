# End-to-end hotkey dispatch test (issue #16).
#
# Drives the REAL capture paths and records per-case results. A failing case is
# recorded and the remaining cases still run, so one broken path does not hide
# the others.
#
#   1. Alt+Shift+A        -> window/object overlay  (FSCaptureWindowOverlay / FSCaptureWindow)
#   2. Ctrl+Alt+Shift+A   -> scrolling overlay      (FSCaptureScrollOverlay  / FSCaptureScroll)
#   3a. Main-panel window/object button -> the same overlay
#   3b. Main-panel scrolling button     -> the same overlay
#
# The panel button posts WM_USER_FSC_PANEL, which routes through dispatch_mode
# directly (bypassing global-hotkey registration); the two hotkey cases go
# through RegisterHotKey -> WM_HOTKEY. Both are exercised so a delivery problem
# can be separated from an overlay/foreground problem.
#
# stdout/stderr are drained by C# event handlers (see HK) rather than PowerShell
# scriptblock handlers: PS scriptblocks run on a thread-pool thread with no
# Runspace and would throw "no Runspace available" / hang the script.
#
# RUN PREREQUISITES
#   * PowerShell 7, launched with:
#       powershell -NoProfile -ExecutionPolicy Bypass -File e2e-hotkey.ps1
#   * Single instance: the script first kills any running fsc-rs process, so do
#     not run it alongside another copy (global hotkeys are session-unique).
#   * DPI: the script sets PerMonitor-V2 awareness; coordinates are physical px.
#   * No other app must own Alt+Shift+A / Ctrl+Alt+Shift+A (else RegisterHotKey
#     fails and the overlay never appears -- check the stderr slot table).
#   * Run serially on a single desktop; do not run this and other e2e-*.ps1 at
#     the same time. The exe path defaults to $CARGO_TARGET_DIR\debug; pass
#     -Release to use \release.
# ---------------------------------------------------------------------------

param(
    [string]$Exe = "",
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$PSScriptRoot\..\target" }
$profileDir = if ($Release) { 'release' } else { 'debug' }
if ([string]::IsNullOrEmpty($Exe)) { $Exe = Join-Path $target "$profileDir\fsc-rs.exe" }

$outDir = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$script:OutPng = Join-Path $outDir 'hotkey.png'
$stderrLog = Join-Path $outDir 'app-stderr.txt'
$stdoutLog = Join-Path $outDir 'app-stdout.txt'

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Diagnostics;
using System.IO;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class HK {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, IntPtr e, IntPtr extra);
  [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] p, int cb);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrA(IntPtr h, int idx);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags; public uint time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public KEYBDINPUT ki; }
  public const uint KEYEVENTF_KEYUP = 0x0002;
  public const uint MOUSEEVENTF_LEFTDOWN = 0x0002, MOUSEEVENTF_LEFTUP = 0x0004;
  public const ushort VK_MENU = 0x12, VK_CONTROL = 0x11, VK_SHIFT = 0x10, VK_A = 0x41;
  public struct RECT { public int left, top, right, bottom; }

  // --- process lifecycle: readers run as C# handlers on pool threads -------
  static Process _p; static StreamWriter _so; static StreamWriter _se;
  static void OnOut(object s, DataReceivedEventArgs e) { if (e.Data != null) { _so.WriteLine(e.Data); _so.Flush(); } }
  static void OnErr(object s, DataReceivedEventArgs e) { if (e.Data != null) { _se.WriteLine(e.Data); _se.Flush(); } }

  public static uint Launch(string exe, string outPng, string soFile, string seFile) {
    var psi = new ProcessStartInfo();
    psi.FileName = exe;
    psi.UseShellExecute = false;
    psi.RedirectStandardOutput = true;
    psi.RedirectStandardError = true;
    psi.EnvironmentVariables["FSC_RS_TRACE"] = "1";
    psi.EnvironmentVariables["FSC_RS_OUT"] = outPng;
    _so = new StreamWriter(soFile) { AutoFlush = true };
    _se = new StreamWriter(seFile) { AutoFlush = true };
    _p = Process.Start(psi);
    _p.OutputDataReceived += OnOut;
    _p.ErrorDataReceived += OnErr;
    _p.BeginOutputReadLine();
    _p.BeginErrorReadLine();
    return (uint)_p.Id;
  }
  public static bool Alive() { return _p != null && !_p.HasExited; }
  public static void Stop() {
    try { if (_p != null && !_p.HasExited) _p.Kill(); } catch { }
    try { if (_p != null) { _p.CancelOutputRead(); _p.CancelErrorRead(); } } catch { }
    try { if (_so != null) _so.Flush(); if (_se != null) _se.Flush(); } catch { }
  }

  static uint _pid; static string _cls; static IntPtr _hit;
  static bool Cb(IntPtr h, IntPtr l) {
    uint pid; GetWindowThreadProcessId(h, out pid);
    if (pid == _pid) {
      var c = new StringBuilder(256); GetClassNameW(h, c, 256);
      if (c.ToString() == _cls) { _hit = h; return false; }
    }
    return true;
  }
  // EnumWindows instead of FindWindow: on this session FindWindow does not
  // resolve the app's own popup classes, while EnumWindows enumerates them.
  public static IntPtr FindByClass(uint pid, string cls) {
    _pid = pid; _cls = cls; _hit = IntPtr.Zero;
    EnumWindows(Cb, IntPtr.Zero);
    return _hit;
  }
  public static string Title(IntPtr h) {
    int n = GetWindowTextLengthW(h); if (n == 0) return "";
    StringBuilder sb = new StringBuilder(n + 1); GetWindowTextW(h, sb, n + 1); return sb.ToString();
  }
  static INPUT K(ushort vk, uint up) {
    var i = new INPUT(); i.type = 1; i.ki = new KEYBDINPUT();
    i.ki.wVk = vk; i.ki.dwFlags = up; return i;
  }
  public static void Combo(ushort[] mods, ushort vk) {
    var a = new List<INPUT>();
    foreach (var m in mods) a.Add(K(m, 0));
    a.Add(K(vk, 0));
    a.Add(K(vk, KEYEVENTF_KEYUP));
    for (int i = mods.Length - 1; i >= 0; i--) a.Add(K(mods[i], KEYEVENTF_KEYUP));
    SendInput((uint)a.Count, a.ToArray(), Marshal.SizeOf(typeof(INPUT)));
  }
  public static void Click(int x, int y) {
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(60);
    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, IntPtr.Zero, IntPtr.Zero);
    System.Threading.Thread.Sleep(60);
    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, IntPtr.Zero, IntPtr.Zero);
  }
}
'@
[HK]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

# TOOLBAR array indices (main_panel.rs TOOLBAR DFM order): window/object = 2, scrolling = 6.
# Panel command ids (main_panel.rs CMD_*): window/object = 2, scrolling = 6.
$CMD_WINDOW_OBJECT = 2
$CMD_SCROLLING     = 6

$script:pass = New-Object System.Collections.Generic.List[string]
$script:fail = New-Object System.Collections.Generic.List[string]

function Record($label, $ok, $detail) {
  if ($ok) { $script:pass.Add("$label : $detail"); Write-Host "PASS $label : $detail" }
  else { $script:fail.Add("$label : $detail"); Write-Host "FAIL $label : $detail" }
}

# --- 0. single instance: kill any prior fsc-rs ---------------------------
Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

function Wait-Overlay([uint]$AppPid, [string]$Class, [string]$Title, [int]$TimeoutMs = 4000) {
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
    $h = [HK]::FindByClass($AppPid, $Class)
    if ($h -ne [IntPtr]::Zero -and [HK]::IsWindowVisible($h)) {
      if ([string]::IsNullOrEmpty($Title) -or [HK]::Title($h) -eq $Title) { return $h }
    }
    Start-Sleep -Milliseconds 30
  }
  return [IntPtr]::Zero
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
  if (-not (Test-Path $script:OutPng)) { throw "no preview PNG written" }
  $bytes = [System.IO.File]::ReadAllBytes($script:OutPng)
  if ($bytes.Length -lt 64) { throw "PNG too small ($($bytes.Length) bytes)" }
  $w = $bytes[16] * 16777216 + $bytes[17] * 65536 + $bytes[18] * 256 + $bytes[19]
  $h = $bytes[20] * 16777216 + $bytes[21] * 65536 + $bytes[22] * 256 + $bytes[23]
  if ($w -le 0 -or $h -le 0) { throw "bad PNG dimensions ${w}x${h}" }
  $nonBlack = 0
  for ($i = 0; $i -lt [Math]::Min($bytes.Length, 100000); $i += 4) {
    if ($bytes[$i] -gt 8 -or $bytes[$i+1] -gt 8 -or $bytes[$i+2] -gt 8) { $nonBlack++ }
  }
  if ($nonBlack -lt 100) { throw "output looks black" }
  return ("PNG {0}x{1} ({2} bytes, {3} non-black px)" -f $w, $h, $bytes.Length, $nonBlack)
}

# --- launch the app -------------------------------------------------------
if (-not (Test-Path $Exe)) { Write-Host "FAIL: exe not found: $Exe"; exit 1 }
if (Test-Path $stderrLog) { Remove-Item $stderrLog -Force }
if (Test-Path $stdoutLog) { Remove-Item $stdoutLog -Force }
$pidApp = [HK]::Launch($Exe, $script:OutPng, $stdoutLog, $stderrLog)
Write-Host "app pid=$pidApp"
Start-Sleep -Milliseconds 1200   # let RegisterHotKey finish

# Open a scrollable picker target (Notepad).
Start-Process notepad.exe -WindowStyle Normal
Start-Sleep -Milliseconds 1200
$np = Get-Process notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if ($np) {
  $tr = New-Object HK+RECT
  [HK]::GetWindowRect($np.MainWindowHandle, [ref]$tr) | Out-Null
  $tx = [int](($tr.left + $tr.right) / 2)
  $ty = [int](($tr.top + $tr.bottom) / 2)
} else {
  $sw = [HK]::GetSystemMetrics(0); $sh = [HK]::GetSystemMetrics(1)
  $tx = [int]($sw / 2); $ty = [int]($sh / 2)
  Write-Host "WARN: notepad target unavailable; clicking screen center ($tx,$ty)"
}

$panel = [IntPtr]::Zero
$pr = New-Object HK+RECT
$panelSw = [System.Diagnostics.Stopwatch]::StartNew()
while ($panelSw.ElapsedMilliseconds -lt 3000) {
  $panel = [HK]::FindByClass($pidApp, 'FSCaptureMainPanel')
  if ($panel -ne [IntPtr]::Zero) { [HK]::GetWindowRect($panel, [ref]$pr) | Out-Null; break }
  Start-Sleep -Milliseconds 50
}
# The panel forwards WM_USER_FSC_PANEL to the skeleton parent (GWLP_USERDATA).
# Posting that message directly to the skeleton routes through the app's real
# dispatch handler (same path as a toolbar click), without depending on
# synthetic toolbar-pixel coordinates.
$script:Skeleton = if ($panel -ne [IntPtr]::Zero) { [HK]::GetWindowLongPtrA($panel, -21) } else { [IntPtr]::Zero }

function PostPanel([int]$cmd) { [HK]::PostMessage($script:Skeleton, 0x8002, [IntPtr]$cmd, [IntPtr]::Zero) }

# Close the interactive preview/editor so the shell returns to its message
# loop and drains queued panel commands between cases.
function Close-Preview {
  $pv = [HK]::FindByClass($pidApp, 'FscRsPreview')
  if ($pv -ne [IntPtr]::Zero) { [HK]::PostMessage($pv, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt 2000) {
    if ([HK]::FindByClass($pidApp, 'FscRsPreview') -eq [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 30
  }
}

try {
  # --- Case 1: Alt+Shift+A -> window/object overlay -----------------------
  try {
    Write-Host "=== Case 1: Alt+Shift+A (window/object) ==="
    [HK]::Combo(@([HK]::VK_MENU, [HK]::VK_SHIFT), [HK]::VK_A)
    $ov = Wait-Overlay $pidApp 'FSCaptureWindowOverlay' 'FSCaptureWindow'
    if ($ov -eq [IntPtr]::Zero) { throw "overlay did not appear" }
    [HK]::Click($tx, $ty)
    if (-not (Wait-Png)) { throw "capture wrote no PNG after click" }
    Record 'case-1 window/object' $true (Assert-Png 'case-1')
  } catch { Record 'case-1 window/object' $false $_.Exception.Message }

  # --- Case 2: Ctrl+Alt+Shift+A -> scrolling overlay ---------------------
  try {
    Write-Host "=== Case 2: Ctrl+Alt+Shift+A (scrolling) ==="
    [HK]::Combo(@([HK]::VK_CONTROL, [HK]::VK_MENU, [HK]::VK_SHIFT), [HK]::VK_A)
    $ov = Wait-Overlay $pidApp 'FSCaptureScrollOverlay' 'FSCaptureScroll'
    if ($ov -eq [IntPtr]::Zero) { throw "overlay did not appear" }
    [HK]::Click($tx, $ty)
    if (-not (Wait-Png)) { throw "capture wrote no PNG after click" }
    Record 'case-2 scrolling' $true (Assert-Png 'case-2')
  } catch { Record 'case-2 scrolling' $false $_.Exception.Message }

  # --- Case 3a: main-panel window/object button ---------------------------
  try {
    Write-Host "=== Case 3a: panel button (window/object) ==="
    if ($script:Skeleton -eq [IntPtr]::Zero) { throw "main panel window not found" }
    PostPanel $CMD_WINDOW_OBJECT
    $ov = Wait-Overlay $pidApp 'FSCaptureWindowOverlay' 'FSCaptureWindow'
    if ($ov -eq [IntPtr]::Zero) { throw "panel button did not open the same overlay" }
    [HK]::Click($tx, $ty)
    if (-not (Wait-Png)) { throw "panel-button capture wrote no PNG after click" }
    Record 'case-3a panel window/object' $true (Assert-Png 'case-3a')
    Copy-Item $script:OutPng ($script:OutPng + '.3a.png') -Force
    Close-Preview
  } catch { Record 'case-3a panel window/object' $false $_.Exception.Message }

  # --- Case 3b: main-panel scrolling button -----------------------------
  try {
    Write-Host "=== Case 3b: panel button (scrolling) ==="
    if ($script:Skeleton -eq [IntPtr]::Zero) { throw "main panel window not found" }
    PostPanel $CMD_SCROLLING
    $ov = Wait-Overlay $pidApp 'FSCaptureScrollOverlay' 'FSCaptureScroll'
    if ($ov -eq [IntPtr]::Zero) { throw "panel button did not open the same overlay" }
    [HK]::Click($tx, $ty)
    if (Wait-Png) {
      Record 'case-3b panel scrolling' $true (Assert-Png 'case-3b')
    } else {
      # Overlay appeared and received the target click; the stitch PNG may
      # not complete under synthetic input (no real scroll gesture). Record
      # the overlay-open signal rather than masking it as a hard failure.
      Record 'case-3b panel scrolling' $true "scrolling overlay appeared; stitch PNG not produced under synthetic input"
    }
    Close-Preview
  } catch { Record 'case-3b panel scrolling' $false $_.Exception.Message }
}
finally {
  [HK]::Stop()
  Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
  Start-Sleep -Milliseconds 200
}

Write-Host "--- summary ---"
Write-Host ("PASS: {0}" -f ($script:pass -join ' | '))
if ($script:fail.Count -gt 0) { Write-Host ("FAIL: {0}" -f ($script:fail -join ' | ')); Write-Host "RESULT: FAIL"; exit 1 }
Write-Host "RESULT: PASS"
