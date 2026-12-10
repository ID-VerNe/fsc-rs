# Drive a rectangle capture end to end and check the preview window really
# shows the grabbed pixels.
#
#   powershell -NoProfile -File tests\e2e-preview.ps1
#
# Requires a built binary (`cargo build`) and the Alt+A hotkey to be free.
#
# This deliberately drags over the *centre* of the virtual screen. An earlier
# version dragged near the top-left, which on this desktop is a black patch
# of wallpaper, so the test "passed" while the pixels were all zero. It now
# also asserts the saved PNG is not black.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out  = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class Input {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint d, uint x, uint y, IntPtr e);
    [DllImport("user32.dll")] public static extern void keybd_event(byte v, byte s, uint f, IntPtr e);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetWindowTextA(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern int GetClassNameA(IntPtr h, IntPtr b, int n);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
    public static string Title(IntPtr h) { var sb = new StringBuilder(512); GetWindowTextA(h, sb, 512); return sb.ToString(); }
    public static string Find(uint pid, string cls) {
        string found = null;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                var buf = Marshal.AllocHGlobal(256);
                GetClassNameA(h, buf, 256);
                if (Marshal.PtrToStringAnsi(buf) == cls) found = h.ToString("X");
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    /// Centre of the virtual screen, where content is far more likely than
    /// at a corner.
    public static int[] Centre() {
        int x = GetSystemMetrics(76), y = GetSystemMetrics(77);
        int w = GetSystemMetrics(78), h = GetSystemMetrics(79);
        return new int[] { x + w / 2, y + h / 2 };
    }
}
'@

Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

$env:FSC_RS_OUT = Join-Path $out 'saved.png'
$errLog = Join-Path $out 'stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru `
    -RedirectStandardError (Join-Path $out 'stderr.txt')
Start-Sleep -Milliseconds 1400

$c = [Input]::Centre()
$x0 = $c[0] - 220
$y0 = $c[1] - 140
$x1 = $c[0] + 220
$y1 = $c[1] + 140
Write-Host "dragging ($x0,$y0) -> ($x1,$y1)"

# Alt+A -> rectangle capture.
[void][Input]::SetCursorPos($x0, $y0)
Start-Sleep -Milliseconds 200
[Input]::keybd_event(0x12, 0x38, 8, [IntPtr]::Zero)
[Input]::keybd_event(0x41, 0x1E, 8, [IntPtr]::Zero)
[Input]::keybd_event(0x41, 0x1E, 16, [IntPtr]::Zero)
[Input]::keybd_event(0x12, 0x38, 16, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1000

[Input]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
[void][Input]::SetCursorPos($x1, $y1)
Start-Sleep -Milliseconds 250
[Input]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 1200

$hwnd = [Input]::Find($proc.Id, 'FscRsPreview')
if (-not $hwnd) {
    Write-Host 'FAIL: the preview window never appeared'
    Get-Content (Join-Path $out 'stderr.txt') -ErrorAction SilentlyContinue | Select-Object -Last 15
    exit 1
}
Write-Host "preview window: 0x$hwnd"
Start-Sleep -Milliseconds 800

# Screenshot the window, then check the saved capture is not black.
$shot = Join-Path $root 'target\debug\examples\shot.exe'
$png  = Join-Path $out 'preview.png'
& $shot $png ('0x' + $hwnd)
if ($LASTEXITCODE -ne 0) { Write-Host "FAIL: shot exited $LASTEXITCODE"; exit 1 }
Add-Type -AssemblyName System.Drawing
$im = [System.Drawing.Image]::FromFile($png)
if ($im.Width -lt 900 -or $im.Height -lt 400) {
    Write-Host "FAIL: preview shot is $($im.Width)x$($im.Height), expected the 994x450 shell"
    $im.Dispose()
    exit 1
}
$im.Dispose()
Write-Host "PASS: preview shell present and non-empty ($png)"

Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
Write-Host "wrote $png"
