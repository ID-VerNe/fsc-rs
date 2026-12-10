# The annotation round trip: capture -> D -> pick the Rectangle tool by its
# traced button rect -> drag a rect on the canvas -> OK -> the preview must
# reload the flattened pixels (before/after saves differ where the rect is).
#
#   powershell -NoProfile -File tests\e2e-annot.ps1
#
# Tool buttons are clicked at the coordinates the page itself reported under
# FSC_RS_TRACE, so the test follows the layout instead of hardcoding pixels.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class A {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint d, uint x, uint y, IntPtr e);
    [DllImport("user32.dll")] public static extern void keybd_event(byte v, byte s, uint f, IntPtr e);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern int GetWindowTextA(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] public static extern bool PostMessageA(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, out POINT p);
    public struct POINT { public int x; public int y; }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, uint f);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
    /// The real-cursor clicks below must land on the draw window, so raise
    /// it first: a bare SetForegroundWindow is refused when the caller is
    /// not the foreground thread.
    public static void Fore(IntPtr h) {
        if (h == IntPtr.Zero) return;
        uint pid;
        uint fg = GetWindowThreadProcessId(GetForegroundWindow(), out pid);
        uint me = GetCurrentThreadId();
        AttachThreadInput(me, fg, 1);
        SetForegroundWindow(h);
        BringWindowToTop(h);
        AttachThreadInput(me, fg, 0);
    }
    public static void Dpi() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    public static IntPtr Find(uint pid, string title) {
        IntPtr f = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            var sb = new StringBuilder(512);
            GetWindowTextA(h, sb, 512);
            if (sb.ToString() == title) { f = h; return false; }
            return true;
        }, IntPtr.Zero);
        return f;
    }
    public static void Key(IntPtr h, uint vk, uint scan) {
        PostMessageA(h, 0x0100, (IntPtr)vk, (IntPtr)scan);
        PostMessageA(h, 0x0101, (IntPtr)vk, (IntPtr)scan);
    }
    /// Real-cursor injection. PostMessage'd WM_MOUSE* messages never reach
    /// winit's event stream (verified: no pointer events, no board reaction),
    /// while the global cursor path is what the overlay drag already uses.
    public static void CMove(int x, int y) { SetCursorPos(x, y); }
    public static void CDown() { mouse_event(2, 0, 0, 0, IntPtr.Zero); }
    public static void CUp() { mouse_event(4, 0, 0, 0, IntPtr.Zero); }
    /// Ctrl+S the way the preview reads it: global Ctrl state plus the key.
    public static void CtrlS(IntPtr h) {
        Fore(h);
        keybd_event(0x11, 0x1D, 0, IntPtr.Zero);
        System.Threading.Thread.Sleep(80);
        keybd_event(0x53, 0x1F, 0, IntPtr.Zero);
        keybd_event(0x53, 0x1F, 2, IntPtr.Zero);
        System.Threading.Thread.Sleep(80);
        keybd_event(0x11, 0x1D, 2, IntPtr.Zero);
    }
    public static bool WaitVisible(IntPtr h, int ms) {
        for (int i = 0; i < ms / 25; i++) {
            if (IsWindowVisible(h) != false) return true;
            System.Threading.Thread.Sleep(25);
        }
        return IsWindowVisible(h) != false;
    }
    public static bool WaitHidden(IntPtr h, int ms) {
        for (int i = 0; i < ms / 25; i++) {
            if (IsWindowVisible(h) == false) return true;
            System.Threading.Thread.Sleep(25);
        }
        return IsWindowVisible(h) == false;
    }
}
'@
[A]::Dpi()

trap {
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    Write-Host "script failed: $_"
    exit 1
}
function Fail($msg) {
    Write-Host "FAIL: $msg"
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    exit 1
}

Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

$env:FSC_RS_OUT   = Join-Path $out 'annot.png'
$env:FSC_RS_TRACE = '1'
$errLog = Join-Path $out 'annot-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog `
    -RedirectStandardOutput (Join-Path $out 'annot-child.out')
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

# --- capture (1920x1080, clamped to the virtual screen) --------------------
$vx = [A]::GetSystemMetrics(76); $vy = [A]::GetSystemMetrics(77)
$vw = [A]::GetSystemMetrics(78); $vh = [A]::GetSystemMetrics(79)
$cx = $vx + $vw / 2; $cy = $vy + $vh / 2
$x0 = [int][Math]::Max($vx, $cx - 960); $y0 = [int][Math]::Max($vy, $cy - 540)
$x1 = [int][Math]::Min($vx + $vw - 1, $cx + 960); $y1 = [int][Math]::Min($vy + $vh - 1, $cy + 540)
[void][A]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[A]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[A]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[A]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[A]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[A]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][A]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[A]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

$prev = [A]::Find($proc.Id, 'FastStone Editor')
$draw = [A]::Find($proc.Id, 'Draw')
if ($prev -eq [IntPtr]::Zero) { Fail 'preview never appeared' }
if ($draw -eq [IntPtr]::Zero) { Fail 'draw window never created' }

# --- the "before" pixels ----------------------------------------------------
[A]::CtrlS($prev)
Start-Sleep -Milliseconds 500
$before = Join-Path $out 'before.png'
Copy-Item (Join-Path $out 'annot.png') $before -Force
if (-not (Test-Path $before)) { Fail 'Ctrl+S did not write the before image' }

# --- open the page and draw -------------------------------------------------
[A]::Key($prev, 0x44, 0x20)
if (-not [A]::WaitVisible($draw, 3000)) { Fail 'D did not show the draw page' }
Start-Sleep -Milliseconds 400
[A]::Fore($draw)
Start-Sleep -Milliseconds 200

$log = Get-Content $errLog -ErrorAction SilentlyContinue
$btn = $log | Where-Object { $_ -match '^\[draw\] btn Rectangle ' } | Select-Object -First 1
$can = $log | Where-Object { $_ -match '^\[draw\] canvas ' } | Select-Object -First 1
if (-not $btn) { Fail 'no traced Rectangle button (is FSC_RS_TRACE honoured?)' }
if (-not $can) { Fail 'no traced canvas rect' }
$bt = ($btn -split ' ')[-4..-1] | ForEach-Object { [double]$_ }
# [draw] canvas x0 y0 x1 y1 @ ppp zoom=z
if ($can -notmatch '^\[draw\] canvas ([\d.]+) ([\d.]+) ([\d.]+) ([\d.]+) @ ([\d.]+) zoom=') {
    Fail "unrecognised canvas trace: $can"
}
$ct = @([double]$matches[1], [double]$matches[2], [double]$matches[3], [double]$matches[4])
$ppp = [double]$matches[5]
Write-Host ("ppp={0} btn=({1},{2})-({3},{4}) canvas=({5},{6})-({7},{8})" -f `
    $ppp, $bt[0], $bt[1], $bt[2], $bt[3], $ct[0], $ct[1], $ct[2], $ct[3])

$org = New-Object A+POINT
[void][A]::ClientToScreen($draw, [ref]$org)

# pick the Rectangle tool
$tx = $org.x + [int](($bt[0] + $bt[2]) / 2 * $ppp)
$ty = $org.y + [int](($bt[1] + $bt[3]) / 2 * $ppp)
[A]::CMove($tx, $ty)
Start-Sleep -Milliseconds 120
[A]::CDown()
Start-Sleep -Milliseconds 80
[A]::CUp()
Start-Sleep -Milliseconds 250

# drag a rect on the canvas
$dx0 = $org.x + [int](($ct[0] + 80) * $ppp)
$dy0 = $org.y + [int](($ct[1] + 80) * $ppp)
$dx1 = $org.x + [int](($ct[0] + 300) * $ppp)
$dy1 = $org.y + [int](($ct[1] + 200) * $ppp)
[A]::CMove($dx0, $dy0)
Start-Sleep -Milliseconds 120
[A]::CDown()
Start-Sleep -Milliseconds 120
[A]::CMove(($dx0 + $dx1) / 2, ($dy0 + $dy1) / 2)
Start-Sleep -Milliseconds 80
[A]::CMove($dx1, $dy1)
Start-Sleep -Milliseconds 80
[A]::CUp()
Start-Sleep -Milliseconds 300

# --- OK and compare ---------------------------------------------------------
[A]::Key($draw, 0x0D, 0x28)
if (-not [A]::WaitHidden($draw, 3000)) { Fail 'Enter did not close the draw page' }
Start-Sleep -Milliseconds 900
[A]::CtrlS($prev)
Start-Sleep -Milliseconds 500

$after = Join-Path $out 'annot.png'
$cmp = python -c @"
import sys
from PIL import Image, ImageChops
a = Image.open(r'$before').convert('RGB')
b = Image.open(r'$after').convert('RGB')
if a.size != b.size:
    print('SIZE', a.size, b.size); sys.exit(0)
diff = ImageChops.difference(a, b)
bbox = diff.getbbox()
px = sum(1 for p in diff.getdata() if p != (0, 0, 0))
tot = a.size[0] * a.size[1]
print('DIFF', px, 'TOT', tot, 'BBOX', bbox)
"@
Write-Host "  $cmp"
$fields = $cmp -split ' '
if ($fields[0] -ne 'DIFF') { Fail "comparison did not run: $cmp" }
$px = [int]$fields[1]; $tot = [int]$fields[3]
if ($px -lt 500) { Fail "only $px pixels changed - the annotation did not reach the preview" }
if ($px -gt $tot / 5) { Fail "$px pixels changed - that is not one rectangle" }
Write-Host "PASS: annotation round trip; $cmp"

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue