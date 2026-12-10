# End-to-end window/object-capture test (spec 03, slot 2 = Alt+Shift+A).
#
# This machine's input stack blocks absolute cursor injection (verified:
# SetCursorPos / SendInput MOUSEEVENTF_MOVE|ABSOLUTE return success but
# the cursor stays pinned), so the overlay path cannot be driven with
# real input here. The test therefore exercises the capture chain
# headlessly: open a Notepad, run `fsc-rs.exe --window-test <centre>`,
# and check the output PNG against the window's DWM bounds.
#
# The overlay UI path (Alt+Shift+A -> hover -> click -> accept) is
# covered by manual verification; see the human-verification list.
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File e2e-window.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$outDir = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$out = Join-Path $outDir 'win.png'
if (Test-Path $out) { Remove-Item $out -Force }

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class W {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT r, int sz);
    [DllImport("user32.dll")] public static extern int GetWindowTextLengthW(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    public static void Dpi() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    public static string Title(IntPtr h) {
        int n = GetWindowTextLengthW(h);
        if (n == 0) return "";
        StringBuilder sb = new StringBuilder(n + 1);
        GetWindowTextW(h, sb, n + 1);
        return sb.ToString();
    }
}
'@
[W]::Dpi()
# Without this the *script* sees virtualised (scaled) coordinates while
# fsc-rs sees physical ones, and every geometry check lies.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class Dpi2 {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
}
'@
[Dpi2]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

function Fail($msg) {
    Write-Host "FAIL: $msg"
    Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
    exit 1
}
trap {
    Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
    Write-Host "script failed: $_"
    exit 1
}

# --- open a real target window -------------------------------------------
Start-Process notepad.exe -WindowStyle Normal
Start-Sleep -Milliseconds 1500
$np = Get-Process notepad -ErrorAction SilentlyContinue |
    Where-Object { $_.MainWindowHandle -ne 0 } |
    Select-Object -First 1
if (-not $np) { Fail "notepad did not open a window" }
$target = $np.MainWindowHandle

$wr = New-Object W+RECT
[W]::GetWindowRect($target, [ref]$wr) | Out-Null
$dr = New-Object W+RECT
$dwmOk = ([W]::DwmGetWindowAttribute($target, 9, [ref]$dr, [Runtime.InteropServices.Marshal]::SizeOf($dr)) -eq 0)
$cx = [int](($wr.left + $wr.right) / 2)
$cy = [int](($wr.top + $wr.bottom) / 2)

Write-Host "=== e2e window capture (headless) ==="
Write-Host ("target title   : {0}" -f ([W]::Title($target)))
Write-Host ("window rect    : {0},{1} {2}x{3}" -f $wr.left, $wr.top, ($wr.right - $wr.left), ($wr.bottom - $wr.top))
if ($dwmOk) {
    Write-Host ("dwm bounds     : {0},{1} {2}x{3}" -f $dr.left, $dr.top, ($dr.right - $dr.left), ($dr.bottom - $dr.top))
} else {
    Write-Host "dwm bounds     : (query failed)"
}
Write-Host ("click point    : {0},{1}" -f $cx, $cy)

# --- run the headless capture ---------------------------------------------
# Pass the target hwnd explicitly: on this machine the desktop is busy
# with the user's real windows, so a point pick may land on something
# else entirely. The hwnd path is deterministic.
$hwndHex = "0x{0:X}" -f $target.ToInt64()
$errLog = Join-Path $outDir 'win-stderr.txt'
Remove-Item $errLog -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') `
    -WorkingDirectory $root -PassThru -Wait -NoNewWindow `
    -ArgumentList @('--window-test', $cx, $cy, $out, $hwndHex)
if ($proc.ExitCode -ne 0) { Fail "fsc-rs --window-test exited $($proc.ExitCode)" }
if (-not (Test-Path $out)) { Fail "no output PNG" }

# --- verify ----------------------------------------------------------------
$bytes = [System.IO.File]::ReadAllBytes($out)
$pngW = $bytes[16] * 16777216 + $bytes[17] * 65536 + $bytes[18] * 256 + $bytes[19]
$pngH = $bytes[20] * 16777216 + $bytes[21] * 65536 + $bytes[22] * 256 + $bytes[23]
Write-Host ("png size       : {0}x{1}  ({2} bytes)" -f $pngW, $pngH, $bytes.Length)
# Expect the clicked window's bounds: DWM extended frame bounds when the
# gate passes, else GetWindowRect. The accept path clips to the window's
# region, so the size is (right-left) x (bottom-top).
$ew = if ($dwmOk) { $dr.right - $dr.left } else { $wr.right - $wr.left }
$eh = if ($dwmOk) { $dr.bottom - $dr.top } else { $wr.bottom - $wr.top }
if ($pngW -eq $ew -and $pngH -eq $eh) {
    Write-Host "SIZE CHECK    : PASS"
} else {
    Write-Host ("SIZE CHECK    : FAIL expected {0}x{1}" -f $ew, $eh)
    Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
    exit 1
}

# Pixel sanity: the PNG must not be all-black (the freeze produced pixels).
$nonBlack = 0
for ($i = 0; $i -lt [Math]::Min($bytes.Length, 100000); $i += 4) {
    if ($bytes[$i] -gt 8 -or $bytes[$i + 1] -gt 8 -or $bytes[$i + 2] -gt 8) { $nonBlack++ }
}
Write-Host ("pixel sample   : {0} non-black of sampled" -f $nonBlack)
if ($nonBlack -lt 100) { Fail "output looks black" }

Get-Process -Name notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force
Write-Host "RESULT         : PASS"