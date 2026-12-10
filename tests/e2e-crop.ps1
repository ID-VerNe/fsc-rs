# Selection-crop e2e (spec 07 step 6.18): capture -> D -> pick the Select
# image tool -> drag a selection rectangle on the canvas -> click the traced
# Crop button -> the page must bake the pixels and shrink the canvas to the
# selection, and the preview must show the crop result.
#
#   powershell -NoProfile -File tests\e2e-crop.ps1
#
# Control rects come from the page's own FSC_RS_TRACE output. The pixel layer
# is initialised on first edit, so after the crop the page displays the
# cropped pixels (base_tex follows board.pixels); the OK path flattens that
# layer into the preview.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class C {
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
    public static void CMove(int x, int y) { SetCursorPos(x, y); }
    public static void CDown() { mouse_event(2, 0, 0, 0, IntPtr.Zero); }
    public static void CUp() { mouse_event(4, 0, 0, 0, IntPtr.Zero); }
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
[C]::Dpi()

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

$env:FSC_RS_OUT   = Join-Path $out 'crop.png'
$env:FSC_RS_TRACE = '1'
$errLog = Join-Path $out 'crop-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog `
    -RedirectStandardOutput (Join-Path $out 'crop-child.out')
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

# --- capture (1920x1080, clamped to the virtual screen) --------------------
$vx = [C]::GetSystemMetrics(76); $vy = [C]::GetSystemMetrics(77)
$vw = [C]::GetSystemMetrics(78); $vh = [C]::GetSystemMetrics(79)
$cx = $vx + $vw / 2; $cy = $vy + $vh / 2
$x0 = [int][Math]::Max($vx, $cx - 960); $y0 = [int][Math]::Max($vy, $cy - 540)
$x1 = [int][Math]::Min($vx + $vw - 1, $cx + 960); $y1 = [int][Math]::Min($vy + $vh - 1, $cy + 540)
[void][C]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[C]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[C]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[C]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[C]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[C]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][C]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[C]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

$prev = [C]::Find($proc.Id, 'FastStone Editor')
$draw = [C]::Find($proc.Id, 'Draw')
if ($prev -eq [IntPtr]::Zero) { Fail 'preview never appeared' }
if ($draw -eq [IntPtr]::Zero) { Fail 'draw window never created' }

# --- open the page and capture "before" -------------------------------------
[C]::Key($prev, 0x44, 0x20)
if (-not [C]::WaitVisible($draw, 3000)) { Fail 'D did not show the draw page' }
Start-Sleep -Milliseconds 400
[C]::Fore($draw)
Start-Sleep -Milliseconds 200

# The "before" pixels: the same grab the page loaded, saved from the preview.
[C]::CtrlS($prev)
Start-Sleep -Milliseconds 500
$before = Join-Path $out 'crop-before.png'
Copy-Item (Join-Path $out 'crop.png') $before -Force
if (-not (Test-Path $before)) { Fail 'Ctrl+S did not write the before image' }

# --- helpers -----------------------------------------------------------------
function Latest-Line([string]$pat) {
    Get-Content $errLog -ErrorAction SilentlyContinue |
        Where-Object { $_ -match $pat } | Select-Object -Last 1
}
function Get-Canvas {
    $l = Latest-Line '^\[draw\] canvas '
    if (-not $l) { return $null }
    $f = $l -split ' '
    # [draw] canvas x0 y0 x1 y1 @ ppp zoom=z  (0-based indices)
    return @{ x0 = [double]$f[2]; y0 = [double]$f[3]
              x1 = [double]$f[4]; y1 = [double]$f[5]
              ppp = [double]$f[7]; zoom = [double]($f[8] -replace 'zoom=', '') }
}

$log = Get-Content $errLog -ErrorAction SilentlyContinue
$btnSel = $log | Where-Object { $_ -match '^\[draw\] btn Select image ' } | Select-Object -First 1
if (-not $btnSel) { Fail 'no traced Select image button (is FSC_RS_TRACE honoured?)' }
$bs = ($btnSel -split ' ')[-4..-1] | ForEach-Object { [double]$_ }

$org = New-Object C+POINT
[void][C]::ClientToScreen($draw, [ref]$org)

$can = Get-Canvas
if (-not $can) { Fail 'no traced canvas geometry' }
$ppp = $can.ppp

# Fit the whole grab so a 400x300 image-px window is reachable on screen;
# at the 100 % opening zoom a 1921x1081 grab is larger than the viewport.
$fit = Latest-Line '^\[draw\] btn Fit '
if (-not $fit) { Fail 'no traced Fit button' }
$ft = $null
for ($i = 0; $i -lt 20; $i++) {
    $parts = $fit -split ' '
    if ($parts.Count -ge 7) { $ft = $parts[-4..-1] | ForEach-Object { [double]$_ }; break }
    Start-Sleep -Milliseconds 100
    $fit = Latest-Line '^\[draw\] btn Fit '
}
if (-not $ft) { Fail 'Fit button trace stayed incomplete' }
[C]::CMove($org.x + [int](($ft[0] + $ft[2]) / 2 * $ppp), $org.y + [int](($ft[1] + $ft[3]) / 2 * $ppp))
Start-Sleep -Milliseconds 120
[C]::CDown()
Start-Sleep -Milliseconds 80
[C]::CUp()
Start-Sleep -Milliseconds 350
$can = Get-Canvas
if (-not $can) { Fail 'no canvas geometry after Fit' }
$ppp = $can.ppp
Write-Host ("  zoom after Fit: {0}" -f $can.zoom)

# Pick the Select image tool.
[C]::CMove($org.x + [int](($bs[0] + $bs[2]) / 2 * $ppp), $org.y + [int](($bs[1] + $bs[3]) / 2 * $ppp))
Start-Sleep -Milliseconds 120
[C]::CDown()
Start-Sleep -Milliseconds 80
[C]::CUp()
Start-Sleep -Milliseconds 250

# --- drag a selection rectangle on the canvas --------------------------------
# A 400x300 px selection at image coords (200,150): the crop must shrink the
# canvas to exactly this window, so the result is easy to verify in PIL.
#
# The panel (with the Crop button) appears once the tool is active, so wait
# for the traced button before dragging; this also absorbs the layout shift
# that the panel causes.
$crop = $null
for ($i = 0; $i -lt 40; $i++) {
    $crop = Latest-Line '^\[draw\] btn Crop '
    if ($crop) { break }
    Start-Sleep -Milliseconds 100
}
if (-not $crop) { Fail 'the Crop button never appeared (selection panel missing)' }
$ct = ($crop -split ' ')[-4..-1] | ForEach-Object { [double]$_ }

# Re-read the canvas geometry after the panel appeared: the layout shift can
# move the canvas rect between the tool click and the drag.
$c = Get-Canvas
if (-not $c) { Fail 'no traced canvas geometry' }
$z = $c.zoom / 100.0
# 100 % opens centred: image px (0,0) is not the canvas corner. Map through
# the traced image rect so the selection lands on the intended pixels.
$img = Latest-Line '^\[draw\] img '
if (-not $img) { Fail 'no traced image rect' }
$im = ($img -split ' ')[-5..-1]
$ix = [double]$im[0]; $iy = [double]$im[1]
$sx = $org.x + [int](($ix + 200 * $z) * $ppp)
$sy = $org.y + [int](($iy + 150 * $z) * $ppp)
$ex = $org.x + [int](($ix + 600 * $z) * $ppp)
$ey = $org.y + [int](($iy + 450 * $z) * $ppp)
[C]::CMove($sx, $sy)
Start-Sleep -Milliseconds 120
[C]::CDown()
Start-Sleep -Milliseconds 120
[C]::CMove(($sx + $ex) / 2, ($sy + $ey) / 2)
Start-Sleep -Milliseconds 80
[C]::CMove($ex, $ey)
Start-Sleep -Milliseconds 80
[C]::CUp()
Start-Sleep -Milliseconds 300

# Wait for the selection to land on the board before clicking Crop: a crop
# with no selection silently refuses.
$sel = $null
for ($i = 0; $i -lt 40; $i++) {
    $sel = Latest-Line '^\[draw\] up at '
    if ($sel) { break }
    Start-Sleep -Milliseconds 100
}
if (-not $sel) { Fail 'the selection drag never reached the board' }
$crop = Latest-Line '^\[draw\] btn Crop '
if (-not $crop) { Fail 'the Crop button disappeared after the drag' }
$ct = ($crop -split ' ')[-4..-1] | ForEach-Object { [double]$_ }

# --- click Crop ---------------------------------------------------------------
[C]::CMove($org.x + [int](($ct[0] + $ct[2]) / 2 * $ppp), $org.y + [int](($ct[1] + $ct[3]) / 2 * $ppp))
Start-Sleep -Milliseconds 150
[C]::CDown()
Start-Sleep -Milliseconds 80
[C]::CUp()

# The crop must bake and shrink; wait for the traced confirmation.
$cropped = $false
for ($i = 0; $i -lt 40; $i++) {
    $l = Latest-Line '^\[draw\] crop -> '
    if ($l) { $cropped = $true; break }
    Start-Sleep -Milliseconds 100
}
if (-not $cropped) { Fail 'the crop never ran (no traced crop confirmation)' }
$l = Latest-Line '^\[draw\] crop -> '
$dim = ($l -split ' -> ')[-1]
# The crop trace is "WxH @ x,y": compare the preview against that exact
# window of the before grab (integer image pixels).
if ($dim -notmatch '^(\d+)x(\d+) @ (\d+),(\d+)$') { Fail "unrecognised crop trace: $dim" }
$ow = [int]$matches[3]; $oh = [int]$matches[4]

# --- OK and compare ----------------------------------------------------------
[C]::Key($draw, 0x0D, 0x28)
if (-not [C]::WaitHidden($draw, 3000)) { Fail 'Enter did not close the draw page' }
Start-Sleep -Milliseconds 900
[C]::CtrlS($prev)
Start-Sleep -Milliseconds 500

$after = Join-Path $out 'crop.png'
$cmp = python -c @"
import sys
from PIL import Image, ImageChops
a = Image.open(r'$before').convert('RGB')
b = Image.open(r'$after').convert('RGB')
print('SIZE', a.size, b.size)
crop = a.crop(($ow, $oh, $ow + b.size[0], $oh + b.size[1]))
if crop.size != b.size:
    print('MISMATCH', crop.size, b.size); sys.exit(0)
diff = ImageChops.difference(crop, b)
px = sum(1 for p in diff.getdata() if p != (0, 0, 0))
print('SAME', px)
"@
Write-Host "  $cmp"
if ($cmp -match 'MISMATCH') { Fail "the cropped preview is not the selection window: $cmp" }
$sameLine = $cmp | Where-Object { $_ -match '^SAME (\d+)' }
if (-not $sameLine) { Fail "comparison did not run: $cmp" }
$same = [int]($Matches[1])
if ($same -gt 0) { Fail "$same pixels differ from the selection window - the crop baked the wrong pixels" }
Write-Host "PASS: selection crop; preview matches the traced ($ow,$oh) window exactly"

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
