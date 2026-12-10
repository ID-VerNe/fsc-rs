# Text-box option round trip (spec 07 step 6.18): capture -> D -> pick the
# Text tool -> drag a text box -> type "AB" -> Enter -> pick blue from the
# traced text-colour palette -> OK -> the preview must reload the flattened
# pixels, and the change area must contain blue glyph ink (the colour edit
# reached the pixels, not just the record).
#
#   powershell -NoProfile -File tests\e2e-textopt.ps1
#
# Control rects come from the page's own FSC_RS_TRACE output, so the test
# follows the layout instead of hardcoding pixels.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class T {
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
[T]::Dpi()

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

$env:FSC_RS_OUT   = Join-Path $out 'textopt.png'
$env:FSC_RS_TRACE = '1'
$errLog = Join-Path $out 'textopt-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog `
    -RedirectStandardOutput (Join-Path $out 'textopt-child.out')
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

# --- capture (1920x1080, clamped to the virtual screen) --------------------
$vx = [T]::GetSystemMetrics(76); $vy = [T]::GetSystemMetrics(77)
$vw = [T]::GetSystemMetrics(78); $vh = [T]::GetSystemMetrics(79)
$cx = $vx + $vw / 2; $cy = $vy + $vh / 2
$x0 = [int][Math]::Max($vx, $cx - 960); $y0 = [int][Math]::Max($vy, $cy - 540)
$x1 = [int][Math]::Min($vx + $vw - 1, $cx + 960); $y1 = [int][Math]::Min($vy + $vh - 1, $cy + 540)
[void][T]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[T]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[T]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[T]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[T]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[T]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][T]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[T]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

$prev = [T]::Find($proc.Id, 'FastStone Editor')
$draw = [T]::Find($proc.Id, 'Draw')
if ($prev -eq [IntPtr]::Zero) { Fail 'preview never appeared' }
if ($draw -eq [IntPtr]::Zero) { Fail 'draw window never created' }

# --- open the page and draw -------------------------------------------------
[T]::Key($prev, 0x44, 0x20)
if (-not [T]::WaitVisible($draw, 3000)) { Fail 'D did not show the draw page' }
Start-Sleep -Milliseconds 400
[T]::Fore($draw)
Start-Sleep -Milliseconds 200

# The "before" pixels: the same grab the page loaded.
[T]::CtrlS($prev)
Start-Sleep -Milliseconds 500
$before = Join-Path $out 'textopt-before.png'
Copy-Item (Join-Path $out 'textopt.png') $before -Force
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
function Wait-Objects([int]$n, [int]$ms) {
    for ($i = 0; $i -lt $ms / 50; $i++) {
        $l = Latest-Line '^\[draw\] objects '
        if ($l) {
            $v = [int](($l -split ' ')[-1])
            if ($v -ge $n) { return $true }
        }
        Start-Sleep -Milliseconds 50
    }
    return $false
}

$log = Get-Content $errLog -ErrorAction SilentlyContinue
$btnText = $log | Where-Object { $_ -match '^\[draw\] btn Text ' } | Select-Object -First 1
if (-not $btnText) { Fail 'no traced Text button (is FSC_RS_TRACE honoured?)' }
$bt = ($btnText -split ' ')[-4..-1] | ForEach-Object { [double]$_ }

$org = New-Object T+POINT
[void][T]::ClientToScreen($draw, [ref]$org)

# pick the Text tool
$can = Get-Canvas
if (-not $can) { Fail 'no traced canvas geometry' }
$ppp = $can.ppp
$tx = $org.x + [int](($bt[0] + $bt[2]) / 2 * $ppp)
$ty = $org.y + [int](($bt[1] + $bt[3]) / 2 * $ppp)
[T]::CMove($tx, $ty)
Start-Sleep -Milliseconds 120
[T]::CDown()
Start-Sleep -Milliseconds 80
[T]::CUp()
Start-Sleep -Milliseconds 250

# --- drag a text box on the canvas ------------------------------------------
$c = Get-Canvas
$z = $c.zoom / 100.0
$sx = $org.x + [int](($c.x0 + 100 * $z) * $ppp)
$sy = $org.y + [int](($c.y0 + 100 * $z) * $ppp)
$ex = $org.x + [int](($c.x0 + 260 * $z) * $ppp)
$ey = $org.y + [int](($c.y0 + 160 * $z) * $ppp)
[T]::CMove($sx, $sy)
Start-Sleep -Milliseconds 120
[T]::CDown()
Start-Sleep -Milliseconds 120
[T]::CMove(($sx + $ex) / 2, ($sy + $ey) / 2)
Start-Sleep -Milliseconds 80
[T]::CMove($ex, $ey)
Start-Sleep -Milliseconds 80
[T]::CUp()
Start-Sleep -Milliseconds 300

if (-not (Wait-Objects 1 3000)) { Fail 'the text box was never created' }

# --- type "AB" and commit ----------------------------------------------------
# Global keybd_event characters: the same path the capture hotkey uses.
# SendKeys targets the foreground window's input queue but does not always
# produce WM_CHAR for an egui text edit; keybd_event does.
[T]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[T]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 80
[T]::keybd_event(0x42, 0x30, 0, [IntPtr]::Zero)
[T]::keybd_event(0x42, 0x30, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 200
[T]::Key($draw, 0x0D, 0x28)  # Enter commits the text edit (not OK)
Start-Sleep -Milliseconds 300

# --- change the text colour to blue -----------------------------------------
# The traced swatch rect is the *text colour* swatch (the text panel is
# showing because the box is selected). Clicking it opens the palette; the
# palette entries are traced as `pal <name> ...` when the popup opens.
$sw = Latest-Line '^\[draw\] swatch opt text color '
if (-not $sw) { Fail 'no traced text-colour swatch' }
$st = ($sw -split ' ')[-4..-1] | ForEach-Object { [double]$_ }
$swx = $org.x + [int](($st[0] + $st[2]) / 2 * $ppp)
$swy = $org.y + [int](($st[1] + $st[3]) / 2 * $ppp)
[T]::CMove($swx, $swy)
Start-Sleep -Milliseconds 150
[T]::CDown()
Start-Sleep -Milliseconds 80
[T]::CUp()
Start-Sleep -Milliseconds 400

# Wait for the palette to be traced, then click "blue".
$pal = $null
for ($i = 0; $i -lt 40; $i++) {
    $pal = Latest-Line '^\[draw\] pal blue '
    if ($pal) { break }
    Start-Sleep -Milliseconds 100
}
if (-not $pal) { Fail 'the colour palette never opened (no traced pal blue)' }
$pt = ($pal -split ' ')[-4..-1] | ForEach-Object { [double]$_ }
$px = $org.x + [int](($pt[0] + $pt[2]) / 2 * $ppp)
$py = $org.y + [int](($pt[1] + $pt[3]) / 2 * $ppp)
[T]::CMove($px, $py)
Start-Sleep -Milliseconds 150
[T]::CDown()
Start-Sleep -Milliseconds 80
[T]::CUp()
Start-Sleep -Milliseconds 400

# --- OK and compare ----------------------------------------------------------
[T]::Key($draw, 0x0D, 0x28)
if (-not [T]::WaitHidden($draw, 3000)) { Fail 'Enter did not close the draw page' }
Start-Sleep -Milliseconds 900
[T]::CtrlS($prev)
Start-Sleep -Milliseconds 500

$after = Join-Path $out 'textopt.png'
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
# Blue glyph ink inside the change area: the colour edit must have reached
# the pixels, not just the object record.
blue = 0
if bbox:
    crop = b.crop(bbox)
    for p in crop.getdata():
        r, g, bl = p
        if bl > 150 and r < 100 and g < 100:
            blue += 1
print('DIFF', px, 'BLUE', blue, 'BBOX', bbox)
"@
Write-Host "  $cmp"
$fields = $cmp -split ' '
if ($fields[0] -ne 'DIFF') { Fail "comparison did not run: $cmp" }
$px = [int]$fields[1]; $blue = [int]$fields[3]
if ($px -lt 100) { Fail "only $px pixels changed - the text edit did not reach the preview" }
if ($blue -lt 20) { Fail "only $blue blue pixels in the change area - the colour edit did not reach the pixels" }
Write-Host "PASS: text option round trip; $cmp"

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue