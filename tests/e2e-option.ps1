# Option-system round trip: capture -> D -> pick Rectangle -> drag a rect ->
# click the pen-colour swatch -> pick a palette colour -> OK -> the preview
# must reload the flattened pixels, and the drawn rectangle's border must
# carry the chosen colour.
#
#   powershell -NoProfile -File tests\e2e-option.ps1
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
public class B {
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
[B]::Dpi()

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

$env:FSC_RS_OUT   = Join-Path $out 'option.png'
$env:FSC_RS_TRACE = '1'
$errLog = Join-Path $out 'option-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog `
    -RedirectStandardOutput (Join-Path $out 'option-child.out')
# Wait until the shell has registered its hotkeys; pressing Alt+A before
# that lands on an unregistered slot and no capture happens.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    $log = Get-Content $errLog -ErrorAction SilentlyContinue
    if ($log -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 500

# --- capture ----------------------------------------------------------------
$vx = [B]::GetSystemMetrics(76); $vy = [B]::GetSystemMetrics(77)
$vw = [B]::GetSystemMetrics(78); $vh = [B]::GetSystemMetrics(79)
$cx = $vx + $vw / 2; $cy = $vy + $vh / 2
$x0 = [int][Math]::Max($vx, $cx - 960); $y0 = [int][Math]::Max($vy, $cy - 540)
$x1 = [int][Math]::Min($vx + $vw - 1, $cx + 960); $y1 = [int][Math]::Min($vy + $vh - 1, $cy + 540)
[void][B]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[B]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[B]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[B]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[B]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[B]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][B]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[B]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1500

$prev = [B]::Find($proc.Id, 'FastStone Editor')
$draw = [B]::Find($proc.Id, 'Draw')
if ($prev -eq [IntPtr]::Zero) { Fail 'preview never appeared' }
if ($draw -eq [IntPtr]::Zero) { Fail 'draw window never created' }

# --- the "before" pixels ----------------------------------------------------
[B]::CtrlS($prev)
Start-Sleep -Milliseconds 500
$before = Join-Path $out 'option-before.png'
Copy-Item (Join-Path $out 'option.png') $before -Force
if (-not (Test-Path $before)) { Fail 'Ctrl+S did not write the before image' }

# --- open the page ----------------------------------------------------------
[B]::Key($prev, 0x44, 0x20)
if (-not [B]::WaitVisible($draw, 3000)) { Fail 'D did not show the draw page' }
Start-Sleep -Milliseconds 400
[B]::Fore($draw)
Start-Sleep -Milliseconds 200

$log = Get-Content $errLog -ErrorAction SilentlyContinue
function Trace($prefix) {
    $line = $log | Where-Object { $_ -match ("^\[draw\] " + $prefix + " ") } | Select-Object -Last 1
    if (-not $line) { Fail "no traced '$prefix' control" }
    return ($line -split ' ')[-4..-1] | ForEach-Object { [double]$_ }
}
$btn = Trace 'btn Rectangle'
$can = $log | Where-Object { $_ -match '^\[draw\] canvas ' } | Select-Object -First 1
if (-not $can) { Fail 'no traced canvas rect' }
$ct = $null; $ppp = 1.0
if ($can -match '^\[draw\] canvas ([\d.]+) ([\d.]+) ([\d.]+) ([\d.]+) @ ([\d.]+) zoom=') {
    $ct = @([double]$matches[1], [double]$matches[2], [double]$matches[3], [double]$matches[4])
    $ppp = [double]$matches[5]
} else {
    Fail "unrecognised canvas trace: $can"
}
Write-Host ("ppp={0}" -f $ppp)

$org = New-Object B+POINT
[void][B]::ClientToScreen($draw, [ref]$org)

function Click($r) {
    $x = $org.x + [int](($r[0] + $r[2]) / 2 * $ppp)
    $y = $org.y + [int](($r[1] + $r[3]) / 2 * $ppp)
    [B]::CMove($x, $y)
    Start-Sleep -Milliseconds 120
    [B]::CDown()
    Start-Sleep -Milliseconds 80
    [B]::CUp()
    Start-Sleep -Milliseconds 250
}

# pick the Rectangle tool
Click $btn
# The Rect page (and its colour swatch) only exists while a shape tool is
# active, so the trace has to be read after the click.
Start-Sleep -Milliseconds 300
$log = Get-Content $errLog -ErrorAction SilentlyContinue
$sw = Trace 'opt opt color'
Write-Host ("swatch=({0},{1})-({2},{3})" -f $sw[0], $sw[1], $sw[2], $sw[3])

# drag a rect on the canvas (keep it inside the traced canvas rect)
$dx0 = $org.x + [int](($ct[0] + 80) * $ppp)
$dy0 = $org.y + [int](($ct[1] + 80) * $ppp)
$dx1 = $org.x + [int](($ct[0] + 300) * $ppp)
$dy1 = $org.y + [int](($ct[1] + 200) * $ppp)
[B]::CMove($dx0, $dy0)
Start-Sleep -Milliseconds 120
[B]::CDown()
Start-Sleep -Milliseconds 120
[B]::CMove(($dx0 + $dx1) / 2, ($dy0 + $dy1) / 2)
Start-Sleep -Milliseconds 80
[B]::CMove($dx1, $dy1)
Start-Sleep -Milliseconds 80
[B]::CUp()
Start-Sleep -Milliseconds 300

# --- change the pen colour to BLUE via the palette popup ---------------------
Click $sw
Start-Sleep -Milliseconds 400
# Evidence shot for docs: the 19-swatch palette with its inline editor.
& (Join-Path $root 'target\debug\examples\shot.exe') (Join-Path $out 'color-full.png') | Out-Null
# The popup's swatch rects are traced under FSC_RS_TRACE; click the blue
# one at the coordinates the page actually reported.
$log2 = Get-Content $errLog -ErrorAction SilentlyContinue
$blueLine = $log2 | Where-Object { $_ -match '^\[draw\] pal blue ' } | Select-Object -Last 1
if (-not $blueLine) { Fail 'palette popup never showed the blue swatch' }
$br = ($blueLine -split ' ')[-4..-1] | ForEach-Object { [double]$_ }
Write-Host ("pal blue=({0},{1})-({2},{3})" -f $br[0], $br[1], $br[2], $br[3])
$px = $org.x + [int](($br[0] + $br[2]) / 2 * $ppp)
$py = $org.y + [int](($br[1] + $br[3]) / 2 * $ppp)
[B]::CMove($px, $py)
Start-Sleep -Milliseconds 150
[B]::CDown()
Start-Sleep -Milliseconds 80
[B]::CUp()
Start-Sleep -Milliseconds 300

# --- OK and compare ---------------------------------------------------------
[B]::Key($draw, 0x0D, 0x28)
if (-not [B]::WaitHidden($draw, 3000)) { Fail 'Enter did not close the draw page' }
Start-Sleep -Milliseconds 900
[B]::CtrlS($prev)
Start-Sleep -Milliseconds 500

$after = Join-Path $out 'option.png'
# The here-string flows through the pipe line by line, so `$cmp` would be a
# string array; join it back into one line before parsing.
$cmp = (python -c @"
import sys
from PIL import Image, ImageChops
a = Image.open(r'$before').convert('RGB')
b = Image.open(r'$after').convert('RGB')
diff = ImageChops.difference(a, b)
bbox = diff.getbbox()
px = sum(1 for p in diff.get_flattened_data() if p != (0, 0, 0))
print('DIFF', px, 'TOT', a.size[0] * a.size[1], 'BBOX', bbox)
if bbox is None:
    sys.exit(0)
# Sample the top edge of the changed region: the rectangle's border.
x0, y0, x1, y1 = bbox
blue = red = other = 0
for x in range(x0, min(x0 + 220, x1)):
    for y in (y0, y0 + 1, y0 + 2):
        r, g, bl = b.getpixel((x, y))
        if bl > 200 and r < 60 and g < 60: blue += 1
        elif r > 200 and bl < 60 and g < 60: red += 1
        else: other += 1
print('BORDER blue=%d red=%d other=%d' % (blue, red, other))
"@) -join ' '
Write-Host "  $cmp"
if ($cmp -notmatch 'DIFF') { Fail "comparison produced no DIFF line: $cmp" }
if ($cmp -notmatch 'BORDER blue=(\d+) red=(\d+)') { Fail "comparison produced no BORDER line: $cmp" }
$blue = [int]($cmp -replace '.*blue=(\d+).*', '$1')
$red  = [int]($cmp -replace '.*red=(\d+).*', '$1')
if ($blue -lt 100) { Fail "only $blue blue pixels on the border - the colour change did not reach the canvas" }
if ($red -gt $blue) { Fail "border still red ($red) - the option change was not applied" }
Write-Host "PASS: option colour reached the canvas; $cmp"

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue