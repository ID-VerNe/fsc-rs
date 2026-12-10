# The full edit loop: capture -> preview -> D -> annotate-free OK -> back to
# preview -> D again (page must be reused, not rebuilt) -> Esc -> preview
# keeps its copy.
#
#   powershell -NoProfile -File tests\e2e-roundtrip.ps1
#
# OK and Cancel are reached with Enter / Esc because the page already binds
# them (spec 05 section 3); posting the key messages avoids depending on
# where egui happens to put the buttons, which would make the test rot every
# time the toolbar changes.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class R {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint d, uint x, uint y, IntPtr e);
    [DllImport("user32.dll")] public static extern void keybd_event(byte v, byte s, uint f, IntPtr e);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] public static extern bool PostMessageA(IntPtr h, uint m, IntPtr w, IntPtr l);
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
    [DllImport("user32.dll")] public static extern int GetWindowTextA(IntPtr h, StringBuilder s, int n);
    public static void Key(IntPtr h, uint vk, uint scan) {
        PostMessageA(h, 0x0100, (IntPtr)vk, (IntPtr)scan);
        PostMessageA(h, 0x0101, (IntPtr)vk, (IntPtr)scan);
    }
    /// True once `h` is visible, polling for up to `ms` milliseconds.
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
[R]::Dpi()

trap {
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    Write-Host "script failed: $_"
    exit 1
}

Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

$env:FSC_RS_OUT = Join-Path $out 'saved.png'
$errLog = Join-Path $out 'roundtrip.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError $errLog `
    -RedirectStandardOutput (Join-Path $out 'child.out')
# Wait for the shell to register its hotkeys; a fixed sleep races cold starts.
$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if ((Get-Content $errLog -ErrorAction SilentlyContinue) -match 'skeleton running') { break }
}
Start-Sleep -Milliseconds 1200

function Fail($msg) {
    Write-Host "FAIL: $msg"
    Get-Content $errLog -ErrorAction SilentlyContinue | Select-Object -Last 15
    # `exit` does not fire the trap, so clean up here or the next run's
    # RegisterHotKey fails against our own leftover process.
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    exit 1
}

# --- capture ----------------------------------------------------------------
# 1920x1080 centred on the virtual screen, clamped to it. A small region can
# land entirely inside a black console window and make a perfectly good
# capture look like a black one - that happened and cost a debugging hour.
$vx = [R]::GetSystemMetrics(76); $vy = [R]::GetSystemMetrics(77)
$vw = [R]::GetSystemMetrics(78); $vh = [R]::GetSystemMetrics(79)
$cx = $vx + $vw / 2; $cy = $vy + $vh / 2
$x0 = [int][Math]::Max($vx, $cx - 960); $y0 = [int][Math]::Max($vy, $cy - 540)
$x1 = [int][Math]::Min($vx + $vw - 1, $cx + 960); $y1 = [int][Math]::Min($vy + $vh - 1, $cy + 540)
[void][R]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[R]::keybd_event(0x12, 0x38, 0, [IntPtr]::Zero)
[R]::keybd_event(0x41, 0x1E, 0, [IntPtr]::Zero)
[R]::keybd_event(0x41, 0x1E, 2, [IntPtr]::Zero)
[R]::keybd_event(0x12, 0x38, 2, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[R]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][R]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[R]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1200

$prev = [R]::Find($proc.Id, 'FastStone Editor')
$draw = [R]::Find($proc.Id, 'Draw')
if ($prev -eq [IntPtr]::Zero) { Fail 'preview never appeared' }
if ($draw -eq [IntPtr]::Zero) { Fail 'draw window never created' }
Write-Host "preview=0x$($prev.ToString('X')) draw=0x$($draw.ToString('X'))"
if ([R]::IsWindowVisible($draw)) { Fail 'draw window is visible before D' }

# --- first D ----------------------------------------------------------------
$t0 = Get-Date
[R]::Key($prev, 0x44, 0x20)
if (-not [R]::WaitVisible($draw, 3000)) { Fail 'D did not show the draw page' }
$first = ((Get-Date) - $t0).TotalMilliseconds
Write-Host ("D #1 -> visible in {0:N0} ms" -f $first)

# --- OK (Enter) -------------------------------------------------------------
[R]::Key($draw, 0x0D, 0x28)   # Enter
if (-not [R]::WaitHidden($draw, 3000)) { Fail 'Enter did not close the draw page' }
if (-not [R]::IsWindowVisible($prev)) { Fail 'Enter also closed the preview' }
Write-Host 'OK: draw hidden, preview alive'

# --- second D: the page must be reused --------------------------------------
$t1 = Get-Date
[R]::Key($prev, 0x44, 0x20)
if (-not [R]::WaitVisible($draw, 3000)) { Fail 'the second D did not re-show the page' }
$second = ((Get-Date) - $t1).TotalMilliseconds
Write-Host ("D #2 -> visible in {0:N0} ms (page reused, not rebuilt)" -f $second)

# --- Cancel (Esc) -----------------------------------------------------------
[R]::Key($draw, 0x1B, 0x01)
if (-not [R]::WaitHidden($draw, 3000)) { Fail 'Esc did not close the draw page' }
if (-not [R]::IsWindowVisible($prev)) { Fail 'Esc also closed the preview' }
Write-Host 'Cancel: draw hidden, preview alive'

# --- verdict ----------------------------------------------------------------
# The page logs its timings with eprintln! (stderr) but the preview reports
# draw outcomes with println! (stdout) - checking only one file made a fully
# passing run look like a failure. Read both.
# The preview drains results on a 30 ms WM_TIMER, so the outcome line can
# lag the window hiding by a few frames; wait for it instead of racing.
$deadline = (Get-Date).AddMilliseconds(2000)
do {
    Start-Sleep -Milliseconds 50
    $log = @(Get-Content $errLog -ErrorAction SilentlyContinue) +
           @(Get-Content (Join-Path $out 'child.out') -ErrorAction SilentlyContinue)
} until (($log -match 'draw cancelled') -or ((Get-Date) -gt $deadline))
$log | Where-Object { $_ -match '\[draw\]|\[preview\]' } | ForEach-Object { Write-Host "  $_" }
if (-not ($log -match 'draw accepted')) { Fail 'the page never reported OK' }
if (-not ($log -match 'draw cancelled')) { Fail 'the page never reported Cancel' }
if ($second -gt $first * 2 + 200) {
    Fail ("the second D took {0:N0} ms vs the first's {1:N0} ms - the page was rebuilt" -f $second, $first)
}
Write-Host ("PASS: round trip works; D#1={0:N0} ms D#2={1:N0} ms" -f $first, $second)

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
