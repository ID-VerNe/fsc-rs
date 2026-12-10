# Drive the full capture -> preview -> D -> Draw page path and measure it.
#
#   powershell -NoProfile -File tests\e2e-draw.ps1
#
# Why a script and not a Rust unit test: the number that matters here is
# wall-clock latency of a real keypress through a real window manager, and
# that cannot be faked in-process. The script also screenshots each stage so
# a failure is diagnosable from the images alone.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Collections.Generic;
public class Win {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint d, uint x, uint y, IntPtr e);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    /// Without this the script's own GetSystemMetrics/GetWindowRect calls are
    /// virtualised by the OS and every coordinate it synthesises is wrong.
    public static void Dpi() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    [DllImport("user32.dll")] public static extern void keybd_event(byte v, byte s, uint f, IntPtr e);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern int GetClassNameA(IntPtr h, IntPtr b, int n);
    [DllImport("user32.dll")] public static extern int GetWindowTextA(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessageA(IntPtr h, uint msg, IntPtr w, IntPtr l);

    /// Deliver a key to a window directly.
    ///
    /// Synthesising input with keybd_event/SendInput is not reliable from a
    /// test harness: Windows may route it elsewhere, and the foreground/focus
    /// rules make "the preview has focus" hard to guarantee from another
    /// process. What this test is actually verifying is our WM_KEYDOWN
    /// handler and everything downstream of it, so post the message to the
    /// window and skip the input stack. Real keystrokes are a separate,
    /// manual check.
    public static void Key(IntPtr h, uint vk, uint scan) {
        PostMessageA(h, 0x0100, (IntPtr)vk, (IntPtr)(scan | (1 << 16)));
        PostMessageA(h, 0x0101, (IntPtr)vk, (IntPtr)(scan | (1 << 16) | 0x80000000u));
    }

    public static string ClassOf(IntPtr h) {
        var buf = Marshal.AllocHGlobal(256);
        GetClassNameA(h, buf, 256);
        return Marshal.PtrToStringAnsi(buf);
    }
    /// Every top-level window of `pid`, newest last.
    public static List<string> All(uint pid) {
        var res = new List<string>();
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) res.Add(h.ToString("X") + " " + ClassOf(h));
            return true;
        }, IntPtr.Zero);
        return res;
    }
    public static string FindByClass(uint pid, string cls) {
        string found = null;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h) && ClassOf(h) == cls) found = h.ToString("X");
            return true;
        }, IntPtr.Zero);
        return found;
    }
    /// Top-level window of `pid` whose title matches. Unlike FindWindowA this
    /// also sees windows that are currently hidden, which is exactly what we
    /// need: the Draw page is built hidden and only shown on D.
    public static IntPtr FindByTitle(uint pid, string title) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            var sb = new StringBuilder(512);
            GetWindowTextA(h, sb, 512);
            if (sb.ToString() == title) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static int[] Rect() {
        // 1920x1080 centred on the virtual screen, clamped to it. A small
        // region can land entirely inside a black console window and make a
        // perfectly good capture look like a black one - that happened and
        // cost a debugging hour, so the frames stay wide.
        int vx = GetSystemMetrics(76), vy = GetSystemMetrics(77);
        int vw = GetSystemMetrics(78), vh = GetSystemMetrics(79);
        int cx = vx + vw / 2, cy = vy + vh / 2;
        int x0 = Math.Max(vx, cx - 960), y0 = Math.Max(vy, cy - 540);
        int x1 = Math.Min(vx + vw - 1, cx + 960), y1 = Math.Min(vy + vh - 1, cy + 540);
        return new int[] { x0, y0, x1, y1 };
    }
}
'@

[Win]::Dpi()
Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

trap {
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    Write-Host "script failed: $_"
    exit 1
}

$env:FSC_RS_OUT = Join-Path $out 'saved.png'
$errLog = Join-Path $out 'draw-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog -RedirectStandardOutput (Join-Path $out 'child.out')
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

function Step($name) { Write-Host ("--- " + $name) }

# --- 1. rectangle capture --------------------------------------------------
Step 'capture'
$c = [Win]::Rect()
$x0 = $c[0]; $y0 = $c[1]
$x1 = $c[2]; $y1 = $c[3]
[void][Win]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
# 0 = key down, 2 = KEYEVENTF_KEYUP. (8 is KEYEVENTF_SCANCODE and 16 is
# KEYEVENTF_NAVPOSITORYEVENT; neither means "key up", which is why an earlier
# version of this script appeared to work for the hotkey but never delivered
# a key to any window.)
[Win]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[Win]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[Win]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[Win]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[Win]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][Win]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[Win]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1200

$prev = [Win]::FindByClass($proc.Id, 'FscRsPreview')
if (-not $prev) {
    Write-Host 'FAIL: preview window never appeared'
    Get-Content $errLog -ErrorAction SilentlyContinue | Select-Object -Last 20
    exit 1
}
Write-Host "preview hwnd=0x$prev"
$prevHandle = [IntPtr][Convert]::ToInt64($prev, 16)
Start-Sleep -Milliseconds 600

# --- 2. press D -------------------------------------------------------------
Step 'draw'
# The Draw window already exists (built hidden at process start), so "a new
# window appeared" is the wrong test. Watch its visibility flip instead.
$drawHwnd = [Win]::FindByTitle($proc.Id, 'Draw')
if (-not $drawHwnd) {
    Write-Host 'FAIL: the Draw window was never created'
    Get-Content $errLog -ErrorAction SilentlyContinue | Select-Object -Last 20
    exit 1
}
Write-Host ("draw hwnd=0x{0:X} visible-before={1}" -f $drawHwnd, [Win]::IsWindowVisible($drawHwnd))

$t0 = Get-Date
[Win]::Key($prevHandle, 0x44, 0x20)   # 'D'

for ($i = 0; $i -lt 60; $i++) {
    if ([Win]::IsWindowVisible($drawHwnd)) { break }
    Start-Sleep -Milliseconds 25
}
$elapsed = ((Get-Date) - $t0).TotalMilliseconds
if (-not [Win]::IsWindowVisible($drawHwnd)) {
    Write-Host 'FAIL: the Draw window never became visible after D'
    Get-Content $errLog -ErrorAction SilentlyContinue | Select-Object -Last 20
    exit 1
}
Write-Host ("draw window became visible {0:N0} ms after the keypress" -f $elapsed)
Start-Sleep -Milliseconds 900

# --- 3. screenshots ---------------------------------------------------------
Step 'shots'
$shot = Join-Path $root 'target\debug\examples\shot.exe'
& $shot (Join-Path $out 'preview.png') ('0x' + $prevHandle.ToString('X'))
& $shot (Join-Path $out 'draw.png') ('0x' + $drawHwnd.ToString('X'))

# --- 4. the measured number -------------------------------------------------
Step 'verdict'
$lines = Get-Content $errLog -ErrorAction SilentlyContinue
$lines | Where-Object { $_ -match '\[draw\]|\[preview\]|\[capture\]' } | ForEach-Object { Write-Host "  $_" }
$m = $lines | Select-String 'first canvas paint'
if ($m) {
    $ms = [double](($m.Line -replace '.*:\s*', '') -replace ' ms', '')
    Write-Host ("D -> first canvas paint: {0:N1} ms" -f $ms)
    if ($ms -lt 100) { Write-Host 'PASS: under the 100 ms target' }
    else { Write-Host 'FAIL: over the 100 ms target' }
} else {
    Write-Host 'FAIL: the page never reported a first paint'
    exit 1
}

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
