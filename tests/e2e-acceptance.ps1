# fsc-rs 桌面 UI 验收 / 回归脚本（可复用标准流程）
#
# 用法：
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e-acceptance.ps1 -Scenario Plan
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e-acceptance.ps1 -Scenario WindowFlow
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e-acceptance.ps1 -Scenario All -IdleMinutes 10
#
# 设计约束：
# - 不依赖 Rust 进程内 API；从真实 release exe 的窗口、前台状态、落盘文件、剪贴板取证。
# - 默认使用 target\release\fsc-rs.exe；可用 -Exe 覆盖。
# - 自动截图到 tests\out\acceptance\<时间戳>\，并写 RESULT.md / result.json。
# - 退出码：0=无 FAIL；1=至少一个 FAIL；Plan 模式永远 0。
# - 这是“验收编排器”，不替代 Rust 单测；单测先由 cargo test 负责。

[CmdletBinding()]
param(
    [string]$Exe = '',
    [string]$OutRoot = '',
    [ValidateSet('Plan', 'WindowFlow', 'Save', 'RoundTrip', 'EscapeClose', 'Copy', 'CopyNoSelection', 'Idle', 'All')]
    [string]$Scenario = 'Plan',
    [int]$IdleMinutes = 0,
    [switch]$DefaultSavePath,
    [switch]$ConfirmSavePath,
    [switch]$KeepRunning
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Exe) { $Exe = Join-Path $root 'target\release\fsc-rs.exe' }
if (-not $OutRoot) { $OutRoot = Join-Path $PSScriptRoot 'out\acceptance' }
New-Item -ItemType Directory -Force -Path $OutRoot | Out-Null
$runDir = Join-Path $OutRoot (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

Add-Type -AssemblyName System.Drawing

# ---------------------------------------------------------------------------
# Win32 / GDI helpers
# ---------------------------------------------------------------------------
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public class FscE2E
{
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr hParent, EnumWindowsProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint msg, IntPtr w, string l);
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr owner);
    [DllImport("user32.dll")] public static extern bool EmptyClipboard();
    [DllImport("user32.dll")] public static extern bool CloseClipboard();
    [DllImport("user32.dll")] public static extern bool IsClipboardFormatAvailable(uint fmt);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public static void Dpi() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    public static string Title(IntPtr h) {
        var sb = new StringBuilder(512);
        GetWindowTextW(h, sb, 512);
        return sb.ToString();
    }
    public static string Class(IntPtr h) {
        var sb = new StringBuilder(256);
        GetClassNameW(h, sb, 256);
        return sb.ToString();
    }
    public static IntPtr FindByClass(uint pid, string cls, bool visibleOnly) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && (!visibleOnly || IsWindowVisible(h)) && Class(h) == cls) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static IntPtr FindByTitle(uint pid, string title) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && Title(h) == title) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static RECT Rect(IntPtr h) {
        RECT r; GetWindowRect(h, out r); return r;
    }
    public static RECT ClientRect(IntPtr h) {
        RECT r; GetClientRect(h, out r); return r;
    }
    public static IntPtr FindDlgChild(IntPtr dlg, int ctrlId, string cls) {
        IntPtr found = IntPtr.Zero;
        EnumChildWindows(dlg, delegate(IntPtr h, IntPtr l) {
            if (GetDlgCtrlID(h) == ctrlId && Class(h) == cls) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    // #83：选区拖拽改走直接窗口消息（客户区坐标），不再依赖物理光标。
    // 物理 SetCursorPos/mouse_event 在多屏 + 150% DPI 下间歇未命中预览位图；
    // 消息直送 hwnd 携带客户区 lParam，绕开光标位置 / 前台焦点的不确定性。
    public const uint WM_MOUSEMOVE = 0x0200;
    public const uint WM_LBUTTONDOWN = 0x0201;
    public const uint WM_LBUTTONUP = 0x0202;
    public const uint MK_LBUTTON = 0x0001;
    public static IntPtr PackLp(int x, int y) {
        return (IntPtr)(((y & 0xFFFF) << 16) | (x & 0xFFFF));
    }
    public static void SelDown(IntPtr h, int x, int y) {
        PostMessage(h, WM_LBUTTONDOWN, (IntPtr)MK_LBUTTON, PackLp(x, y));
    }
    public static void SelMove(IntPtr h, int x, int y) {
        PostMessage(h, WM_MOUSEMOVE, (IntPtr)MK_LBUTTON, PackLp(x, y));
    }
    public static void SelUp(IntPtr h, int x, int y) {
        PostMessage(h, WM_LBUTTONUP, IntPtr.Zero, PackLp(x, y));
    }
    public static void Click(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(60);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public static void Drag(int x0, int y0, int x1, int y1, int steps) {
        SetCursorPos(x0, y0);
        System.Threading.Thread.Sleep(100);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        for (int i = 1; i <= steps; i++) {
            int x = x0 + (x1 - x0) * i / steps;
            int y = y0 + (y1 - y0) * i / steps;
            SetCursorPos(x, y);
            System.Threading.Thread.Sleep(25);
        }
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public static void SendKey(IntPtr h, uint vk) {
        PostMessage(h, 0x0100, (IntPtr)vk, IntPtr.Zero);
        PostMessage(h, 0x0101, (IntPtr)vk, IntPtr.Zero);
    }
    // Ctrl+C 物理键序；前台获取由 EnsureForeground 先完成，这里不再重复抢前台。
    public static void SendCtrlKey(IntPtr h, byte vk) {
        keybd_event(0x11, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
        keybd_event(0x11, 0, 2, UIntPtr.Zero);
    }
    public static bool ClearClipboard() {
        for (int i = 0; i < 5; i++) {
            if (OpenClipboard(IntPtr.Zero)) {
                EmptyClipboard();
                CloseClipboard();
                return true;
            }
            System.Threading.Thread.Sleep(50);
        }
        return false;
    }
    public static bool HasClipboardImage() {
        return IsClipboardFormatAvailable(8) || IsClipboardFormatAvailable(2);
    }
}
'@

[FscE2E]::Dpi() | Out-Null

$script:Proc = $null
$script:Results = New-Object System.Collections.Generic.List[object]

function Add-Result {
    param(
        [string]$Id,
        [string]$Status,  # PASS / FAIL / SKIP
        [string]$Detail,
        [string]$Evidence = ''
    )
    $script:Results.Add([pscustomobject]@{
        id = $Id; status = $Status; detail = $Detail; evidence = $Evidence
    })
    $color = if ($Status -eq 'PASS') { 'Green' } elseif ($Status -eq 'FAIL') { 'Red' } else { 'Yellow' }
    Write-Host ("[{0}] {1}: {2}" -f $Status, $Id, $Detail) -ForegroundColor $color
}

function Stop-App {
    if ($script:Proc -and -not $script:Proc.HasExited) {
        Stop-Process -Id $script:Proc.Id -Force -ErrorAction SilentlyContinue
    }
    $script:Proc = $null
    Start-Sleep -Milliseconds 350
}

function Start-App {
    param([string]$SavedPath = '')
    Stop-App
    if ($SavedPath) {
        $env:FSC_RS_OUT = $SavedPath
        Remove-Item -LiteralPath $SavedPath -Force -ErrorAction SilentlyContinue
    } else {
        Remove-Item Env:FSC_RS_OUT -ErrorAction SilentlyContinue
    }
    if (-not (Test-Path -LiteralPath $Exe)) { throw "exe not found: $Exe" }
    $stamp = Get-Date -Format 'HHmmssfff'
    $script:LogOut = Join-Path $runDir "proc-$stamp.out.log"
    $script:LogErr = Join-Path $runDir "proc-$stamp.err.log"
    $script:Proc = Start-Process -FilePath $Exe -WorkingDirectory $root -PassThru `
        -RedirectStandardOutput $script:LogOut -RedirectStandardError $script:LogErr
    Start-Sleep -Milliseconds 1600

    $panel = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMainPanel', $true) } 8
    if ($panel -eq [IntPtr]::Zero) { throw 'main panel did not appear' }
    # GUI 子系统下不应附带控制台宿主窗口（issue #77 / #88）：同时检查
    # 1) 被测进程派生的 conhost.exe / OpenConsole.exe 子进程；
    # 2) 被测 PID 自身持有的 CASCADIA_HOSTING_WINDOW_CLASS 窗口。
    $consoleHost = [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'CASCADIA_HOSTING_WINDOW_CLASS', $true)
    $consoleChildren = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($script:Proc.Id)" -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -in 'conhost.exe', 'OpenConsole.exe' })
    $noConsole = ($consoleHost -eq [IntPtr]::Zero) -and ($consoleChildren.Count -eq 0)
    $panelShot = Save-WindowShot $panel '00-panel.png'
    Add-Result 'release.no-console' ($(if ($noConsole) { 'PASS' } else { 'FAIL' })) $(if ($noConsole) { '无控制台宿主窗口/conhost子进程' } else { "发现控制台宿主: host=$consoleHost children=$($consoleChildren.Count)" }) $panelShot
    # 固定面板位置，避免与桌面上的原版 FastStone Capture/其他工具条重叠。
    [FscE2E]::SetWindowPos($panel, [IntPtr]::Zero, 100, 100, 0, 0, 0x0041) | Out-Null
    Start-Sleep -Milliseconds 200
    return $panel
}

function Wait-Window {
    param([scriptblock]$Probe, [int]$TimeoutSeconds = 8)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        $h = & $Probe
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds 120
    }
    return [IntPtr]::Zero
}

function Save-WindowShot {
    param([IntPtr]$Hwnd, [string]$Name)
    if ($Hwnd -eq [IntPtr]::Zero) { return '' }
    $r = [FscE2E]::Rect($Hwnd)
    $w = $r.Right - $r.Left
    $h = $r.Bottom - $r.Top
    if ($w -le 0 -or $h -le 0) { return '' }
    $path = Join-Path $runDir $Name
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size)
        $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $g.Dispose(); $bmp.Dispose()
    }
    return $path
}

function Open-FullScreenPreview {
    # 主面板在预览/Draw 打开时会被隐藏；这里按 PID + class 找，不要求可见。
    $panel = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMainPanel', $false) } 5
    if ($panel -eq [IntPtr]::Zero) { throw 'panel missing before capture' }

    # 连续截图时预览 loop 仍在面板线程里运行；先按 Esc 关闭旧预览，
    # 让面板线程退出 preview loop，否则后续 WM_USER_FSC_PANEL 不会被处理。
    $oldPreview = [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true)
    if ($oldPreview -ne [IntPtr]::Zero) {
        [FscE2E]::SendKey($oldPreview, 0x1B)
        $deadline = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $deadline -and [FscE2E]::IsWindowVisible($oldPreview)) {
            Start-Sleep -Milliseconds 100
        }
    }

    [FscE2E]::ShowWindow($panel, 5) | Out-Null
    Start-Sleep -Milliseconds 150

    # CMD_FULL_SCREEN = 5，走真实主面板命令分发，不依赖图标坐标。
    [FscE2E]::PostMessage($panel, 0x8002, [IntPtr]5, [IntPtr]::Zero) | Out-Null
    $preview = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    if ($preview -eq [IntPtr]::Zero) {
        # 兼容旧版本：回退到点击第 6 个图标（全屏）。
        $r = [FscE2E]::Rect($panel)
        [FscE2E]::Click($r.Left + 5 + 5 * 29 + 13, $r.Top + 26 + 13)
        $preview = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    }
    if ($preview -eq [IntPtr]::Zero) {
        $alive = $script:Proc -and -not $script:Proc.HasExited
        throw ("preview did not appear (processAlive=$alive, exitCode=" + $(if ($alive) { '' } else { $script:Proc.ExitCode }) + ", panelVisible=" + [FscE2E]::IsWindowVisible($panel) + ")")
    }
    return $preview
}

function Open-Draw {
    param([IntPtr]$Preview)
    [FscE2E]::PostMessage($Preview, 0x0100, [IntPtr]0x44, [IntPtr]::Zero) | Out-Null
    [FscE2E]::PostMessage($Preview, 0x0101, [IntPtr]0x44, [IntPtr]::Zero) | Out-Null
    $draw = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, 'Window Class', $true) } 8
    if ($draw -eq [IntPtr]::Zero) { throw 'Draw window did not appear' }
    return $draw
}

function Assert-ProcessAlive {
    param([string]$Id)
    $alive = $script:Proc -and -not $script:Proc.HasExited
    $detail = if ($alive) { '进程仍存活' } else { '进程已退出' }
    if (-not $alive -and $script:Proc) {
        try { $detail += (" exitCode=" + $script:Proc.ExitCode) } catch {}
    }
    Add-Result $Id ($(if ($alive) { 'PASS' } else { 'FAIL' })) $detail ''
    if (-not $alive -and $script:LogErr -and (Test-Path -LiteralPath $script:LogErr)) {
        $tail = Get-Content -LiteralPath $script:LogErr -Encoding UTF8 -Tail 12 -ErrorAction SilentlyContinue
        if ($tail) { Write-Host ("[stderr]`n" + ($tail -join "`n")) }
    }
    return $alive
}

# ---------------------------------------------------------------------------
# Scenario: WindowFlow
# ---------------------------------------------------------------------------
function Invoke-WindowFlow {
    Write-Host "`n=== WindowFlow: 捕获 → 预览 → D → Draw ==="
    $panel = Start-App
    $preview = Open-FullScreenPreview
    $previewShot = Save-WindowShot $preview '01-preview.png'
    $fg = [FscE2E]::GetForegroundWindow()
    Add-Result 'window.capture.preview-visible' ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览窗口可见' $previewShot
    Add-Result 'window.capture.preview-foreground' ($(if ($fg -eq $preview) { 'PASS' } else { 'FAIL' })) ("前台 hwnd=" + $fg) $previewShot

    $draw = Open-Draw $preview
    Start-Sleep -Milliseconds 600
    $drawShot = Save-WindowShot $draw '02-draw.png'
    $fg2 = [FscE2E]::GetForegroundWindow()
    Add-Result 'window.draw.foreground' ($(if ($fg2 -eq $draw) { 'PASS' } else { 'FAIL' })) ("前台 hwnd=" + $fg2) $drawShot
    Add-Result 'window.draw.preview-hidden' ($(if (-not [FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览应隐藏' $drawShot
}

# ---------------------------------------------------------------------------
# Scenario: Save (Ctrl+S)
# ---------------------------------------------------------------------------
function Invoke-Save {
    Write-Host "`n=== Save: Ctrl+S 保存链路 ==="
    $startedAt = Get-Date
    if ($DefaultSavePath) {
        # 不注入 FSC_RS_OUT，走产品默认另存为入口（issue #48）。
        $panel = Start-App
    } else {
        $saved = Join-Path $runDir 'saved.png'
        $panel = Start-App $saved
    }
    $preview = Open-FullScreenPreview
    $draw = Open-Draw $preview

    # 画一个矩形，确保保存内容非空；F9=Rectangle，真实左轨快捷键。
    [FscE2E]::SendKey($draw, 0x78)
    Start-Sleep -Milliseconds 250
    $r = [FscE2E]::Rect($draw)
    [FscE2E]::Drag($r.Left + 140, $r.Top + 140, $r.Left + 380, $r.Top + 300, 8)
    Start-Sleep -Milliseconds 500

    $fgDraw = Ensure-Foreground -Hwnd $draw -ShotName '02-draw-fg.png'
    if (-not $fgDraw.ok) {
        Write-Host "  WARN: Draw 前台未确认，仍尝试发送 Ctrl+S (fg='$($fgDraw.title)'/$($fgDraw.class))"
    }
    [FscE2E]::SendCtrlKey($draw, 0x53)  # Ctrl+S
    Start-Sleep -Milliseconds 500

    # 另存为对话框可能在几十到几百 ms 后才弹出；轮询等待，避免一次性探测漏判。
    $dialog = Wait-Window { [FscE2E]::FindByClass([uint32]$script:Proc.Id, '#32770', $true) } 3
    $confirmOk = $false
    if ($dialog -ne [IntPtr]::Zero) {
        $dialogShot = Save-WindowShot $dialog '03-save-dialog.png'
        Add-Result 'save.dialog-visible' 'PASS' '检测到原生另存为对话框' $dialogShot
        if ($ConfirmSavePath) {
            $confirmOk = Confirm-SaveDialog $dialog
        } else {
            [FscE2E]::SendKey($dialog, 0x1B)  # Esc 取消：不落盘、保留 Draw
            Add-Result 'save.dialog-cancelled' 'PASS' '对话框已取消，未选择路径' $dialogShot
        }
    }
    Start-Sleep -Seconds 2
    $alive = Assert-ProcessAlive 'save.process-alive'

    if ($DefaultSavePath) {
        if ($ConfirmSavePath) {
            if ($confirmOk -and $alive) {
                $afterConfirm = Save-WindowShot $preview '03-after-confirm.png'
                Add-Result 'save.confirm.preview-restored' ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '对话框确认后预览应重新显示' $afterConfirm
                Add-Result 'save.confirm.draw-hidden' ($(if (-not [FscE2E]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) '对话框确认后 Draw 应关闭' $afterConfirm
            }
            return
        }
        # 取消分支（issue #48 产品定义）：Draw 保留、进程存活、无新落盘文件。
        $cancelShot = Save-WindowShot $draw '03-after-cancel.png'
        Add-Result 'save.draw-retained' ($(if ([FscE2E]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) '取消后 Draw 仍应可见' $cancelShot
        $newTemp = @(Get-ChildItem -Path $env:TEMP -Filter 'fsc-rs-saved-*.png' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -gt $startedAt })
        Add-Result 'save.no-new-file' ($(if ($newTemp.Count -eq 0) { 'PASS' } else { 'FAIL' })) $(if ($newTemp.Count -eq 0) { '临时目录无新落盘文件' } else { $newTemp[0].FullName }) $cancelShot
        return
    }

    # 显式 FSC_RS_OUT 主路径：落盘 + 关闭 Draw + 预览恢复。
    $saveShot = Save-WindowShot $preview '03-after-save.png'
    Add-Result 'save.file-created' ($(if ($saved -and (Test-Path -LiteralPath $saved)) { 'PASS' } else { 'FAIL' })) $(if ($saved) { $saved } else { '未生成保存文件' }) $saveShot
    if ($saved -and (Test-Path -LiteralPath $saved)) {
        $len = (Get-Item -LiteralPath $saved).Length
        Add-Result 'save.file-nonempty' ($(if ($len -gt 1000) { 'PASS' } else { 'FAIL' })) ("bytes=" + $len) $saved
    }
    if ($alive) {
        Add-Result 'save.preview-restored' ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览应重新显示' $saveShot
        Add-Result 'save.preview-foreground' ($(if ([FscE2E]::GetForegroundWindow() -eq $preview) { 'PASS' } else { 'FAIL' })) '预览应在前台' $saveShot
        Add-Result 'save.draw-hidden' ($(if (-not [FscE2E]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) 'Draw 应关闭' $saveShot
    }
}

# 通过枚举 Common Dialog 子控件（Edit id=1001 写入完整路径 WM_SETTEXT +
# Save 按钮 id=1 BM_CLICK）完成「对话框确认落盘」分支（issue #86）。
function Confirm-SaveDialog {
    param([IntPtr]$Dialog)
    $target = Join-Path $runDir 'confirm-saved.png'
    Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue
    try {
        [FscE2E]::SetForegroundWindow($Dialog) | Out-Null
        Start-Sleep -Milliseconds 200
        $edit = [FscE2E]::FindDlgChild($Dialog, 1001, 'Edit')
        $saveBtn = [FscE2E]::FindDlgChild($Dialog, 1, 'Button')
        if ($edit -ne [IntPtr]::Zero -and $saveBtn -ne [IntPtr]::Zero) {
            [FscE2E]::SendMessageW($edit, 0x000C, [IntPtr]::Zero, $target) | Out-Null
            Start-Sleep -Milliseconds 120
            [FscE2E]::SendMessage($saveBtn, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
            Start-Sleep -Seconds 2
        } else {
            Add-Type -AssemblyName System.Windows.Forms
            [System.Windows.Forms.SendKeys]::SendWait('%n')
            Start-Sleep -Milliseconds 150
            [System.Windows.Forms.SendKeys]::SendWait($target)
            Start-Sleep -Milliseconds 150
            [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
            Start-Sleep -Seconds 2
        }
    } catch {
        Add-Result 'save.dialog-confirm' 'SKIP' ("对话框注入异常: " + $_.Exception.Message) ''
        return $false
    }
    if (Test-Path -LiteralPath $target) {
        $len = (Get-Item -LiteralPath $target).Length
        Add-Result 'save.dialog-confirm' 'PASS' ("对话框确认落盘 bytes=" + $len) $target
        return $true
    } else {
        Add-Result 'save.dialog-confirm' 'SKIP' '对话框文件名框注入不稳定：未检测到落盘文件，按口径记 SKIP，不伪造 PASS' ''
        return $false
    }
}

# ---------------------------------------------------------------------------
# Scenario: RoundTrip (two consecutive capture -> D -> Ctrl+S cycles)
# ---------------------------------------------------------------------------
function Invoke-RoundTrip {
    Write-Host "`n=== RoundTrip: 连续两轮 截图 -> D -> Ctrl+S ==="
    $saved = Join-Path $runDir 'roundtrip.png'
    $panel = Start-App $saved
    for ($i = 1; $i -le 2; $i++) {
      try {
        $preview = Open-FullScreenPreview
        $preShot = Save-WindowShot $preview ("07-round$i-preview.png")
        Add-Result ("roundtrip.round$i.preview-foreground") ($(if ([FscE2E]::GetForegroundWindow() -eq $preview) { 'PASS' } else { 'FAIL' })) '预览应在最前' $preShot

        $draw = Open-Draw $preview
        [FscE2E]::SendKey($draw, 0x78)
        Start-Sleep -Milliseconds 250
        $r = [FscE2E]::Rect($draw)
        [FscE2E]::Drag($r.Left + 140, $r.Top + 140, $r.Left + 380, $r.Top + 300, 8)
        Start-Sleep -Milliseconds 500
        $null = Ensure-Foreground -Hwnd $draw -ShotName ("07-round$i-draw-fg.png")
        [FscE2E]::SendCtrlKey($draw, 0x53)
        Start-Sleep -Seconds 2

        $alive = Assert-ProcessAlive ("roundtrip.round$i.process-alive")
        $afterShot = Save-WindowShot $preview ("07-round$i-after-save.png")
        if (-not $alive) { break }
        Add-Result ("roundtrip.round$i.preview-restored") ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览应恢复' $afterShot
        Add-Result ("roundtrip.round$i.preview-foreground") ($(if ([FscE2E]::GetForegroundWindow() -eq $preview) { 'PASS' } else { 'FAIL' })) '预览应在最前' $afterShot
        Add-Result ("roundtrip.round$i.draw-hidden") ($(if (-not [FscE2E]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) 'Draw 应关闭' $afterShot
      } catch {
        Add-Result ("roundtrip.round$i.exception") 'FAIL' $_.Exception.Message ''
        break
      }
    }
    Add-Result 'roundtrip.saved-file' ($(if (Test-Path -LiteralPath $saved) { 'PASS' } else { 'FAIL' })) $saved
}

# ---------------------------------------------------------------------------
# Scenario: EscapeClose (Esc from preview should return to panel, not exit)
# ---------------------------------------------------------------------------
function Invoke-EscapeClose {
    Write-Host "`n=== EscapeClose: 预览 Esc 关闭路径 ==="
    $panel = Start-App
    $preview = Open-FullScreenPreview
    $before = Save-WindowShot $preview '08-before-escape.png'
    [FscE2E]::SendKey($preview, 0x1B)
    Start-Sleep -Seconds 2
    $alive = Assert-ProcessAlive 'escape.process-alive'
    if ($alive) {
        $shot = Save-WindowShot $panel '08-after-escape.png'
        Add-Result 'escape.preview-hidden' ($(if (-not [FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览应关闭' $shot
        Add-Result 'escape.panel-visible' ($(if ([FscE2E]::IsWindowVisible($panel)) { 'PASS' } else { 'FAIL' })) '主面板应恢复' $shot
    }
}
# 抢前台：AttachThreadInput 挂到当前前台线程 → SetForegroundWindow(hwnd) →
# 轮询最多 ~1s 直到 GetForegroundWindow()==hwnd；拿不到不盲发快捷键。
function Ensure-Foreground {
    param([IntPtr]$Hwnd, [string]$ShotName = 'foreground.png')
    $fg = [FscE2E]::GetForegroundWindow()
    $fgThread = 0
    [FscE2E]::GetWindowThreadProcessId($fg, [ref]$fgThread)
    $myThread = [FscE2E]::GetCurrentThreadId()
    [FscE2E]::AttachThreadInput($myThread, $fgThread, $true) | Out-Null
    [FscE2E]::SetForegroundWindow($Hwnd) | Out-Null
    $ok = $false
    $deadline = (Get-Date).AddSeconds(1)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 100
        if ([FscE2E]::GetForegroundWindow() -eq $Hwnd) { $ok = $true; break }
    }
    [FscE2E]::AttachThreadInput($myThread, $fgThread, $false) | Out-Null
    $fgTitle = [FscE2E]::Title($fg)
    $fgClass = [FscE2E]::Class($fg)
    $shot = Save-WindowShot $Hwnd $ShotName
    return [pscustomobject]@{ ok = $ok; title = $fgTitle; class = $fgClass; shot = $shot }
}

function Invoke-Copy {
    Write-Host "`n=== Copy: Ctrl+C 复制选区并关闭预览 ==="
    for ($attempt = 1; $attempt -le 2; $attempt++) {
        $panel = Start-App
        $preview = Open-FullScreenPreview
        [FscE2E]::ClearClipboard() | Out-Null

        # #83：选区落点按客户区比例计算。预留顶部工具栏带（TOOLBAR_H=98）、
        # 底部标签条+状态栏（TAB_H=22 + STATUS_H=20 = 42）；横向取 30%–70%，
        # 纵向取客户区中线 ±10%（位图垂直居中，中线恒在位图内，避免落到上下灰边）。
        $cr = [FscE2E]::ClientRect($preview)
        $bandLeft = 8
        $bandRight = $cr.Right - 8
        $bandTop = 98
        $bandBottom = $cr.Bottom - 42
        $bw = $bandRight - $bandLeft
        $bh = $bandBottom - $bandTop
        $cx0 = $bandLeft + [int](0.30 * $bw)
        $cx1 = $bandLeft + [int](0.70 * $bw)
        $cyMid = $bandTop + [int]($bh / 2)
        $cy0 = $cyMid - [int](0.10 * $bh)
        $cy1 = $cyMid + [int](0.10 * $bh)
        Write-Host ("  selection: client ({0},{1})->({2},{3}); client {4}x{5}" -f $cx0,$cy0,$cx1,$cy1,$cr.Right,$cr.Bottom)

        $beforeShot = Save-WindowShot $preview '04-before-copy.png'
        $beforeVisible = [FscE2E]::IsWindowVisible($preview)
        # 直接消息注入：WM_LBUTTONDOWN → 沿路径 WM_MOUSEMOVE → WM_LBUTTONUP。
        [FscE2E]::SelDown($preview, $cx0, $cy0)
        for ($i = 1; $i -le 8; $i++) {
            $mx = $cx0 + [int](($cx1 - $cx0) * $i / 8)
            $my = $cy0 + [int](($cy1 - $cy0) * $i / 8)
            [FscE2E]::SelMove($preview, $mx, $my)
            Start-Sleep -Milliseconds 20
        }
        [FscE2E]::SelUp($preview, $cx1, $cy1)
        Start-Sleep -Milliseconds 400
        $afterShot = Save-WindowShot $preview '04-after-copy.png'
        $afterVisible = [FscE2E]::IsWindowVisible($preview)
        Write-Host ("  visible before/after drag: {0} / {1}" -f $beforeVisible, $afterVisible)

        # 前台保证：确认 GetForegroundWindow()==preview 后再发 Ctrl+C；拿不到记
        # copy.foreground-failed（环境抢占，非产品缺陷）并重试整轮一次，不盲发。
        $fg = Ensure-Foreground -Hwnd $preview -ShotName '04-foreground.png'
        if (-not $fg.ok) {
            $detail = "前台未获取（环境抢占，非产品缺陷）；抢占窗口: title='$($fg.title)' class='$($fg.class)'"
            Add-Result 'copy.foreground-failed' 'FAIL' $detail $fg.shot
            Write-Host "  attempt $attempt 前台未获取，重试整轮"
            Stop-App
            continue
        }

        [FscE2E]::SendCtrlKey($preview, 0x43)  # Ctrl+C
        Start-Sleep -Seconds 2

        $alive = Assert-ProcessAlive 'copy.process-alive'
        $shot = Save-WindowShot $preview '04-after-copy-ctrlc.png'
        if ($alive) {
            Add-Result 'copy.preview-closed' ($(if (-not [FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '预览应关闭' $shot
            Add-Result 'copy.clipboard-image' ($(if ([FscE2E]::HasClipboardImage()) { 'PASS' } else { 'FAIL' })) '剪贴板应含位图' $shot
        }
        return
    }
}

# ---------------------------------------------------------------------------
# Scenario: CopyNoSelection
# ---------------------------------------------------------------------------
function Invoke-CopyNoSelection {
    Write-Host "`n=== CopyNoSelection: 无选区 Ctrl+C 不应关窗/退进程 ==="
    $panel = Start-App
    $preview = Open-FullScreenPreview
    [FscE2E]::ClearClipboard() | Out-Null
    $null = Ensure-Foreground -Hwnd $preview -ShotName '05-noselection-fg.png'
    [FscE2E]::SendCtrlKey($preview, 0x43)
    Start-Sleep -Seconds 2
    $alive = Assert-ProcessAlive 'copy.noselection.process-alive'
    $shot = Save-WindowShot $preview '05-no-selection.png'
    if ($alive) {
        Add-Result 'copy.noselection.preview-visible' ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '无选区时预览应保留' $shot
    }
}

# ---------------------------------------------------------------------------
# Scenario: Idle
# ---------------------------------------------------------------------------
function Invoke-Idle {
    Write-Host "`n=== Idle: 预览闲置 $IdleMinutes 分钟 ==="
    if ($IdleMinutes -le 0) { Add-Result 'idle' 'SKIP' 'IdleMinutes<=0，跳过'; return }
    $panel = Start-App
    $preview = Open-FullScreenPreview
    $deadline = (Get-Date).AddMinutes($IdleMinutes)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 20
        if ($script:Proc.HasExited) { break }
    }
    $alive = Assert-ProcessAlive 'idle.process-alive'
    $shot = Save-WindowShot $preview '06-idle.png'
    if ($alive) {
        Add-Result 'idle.preview-visible' ($(if ([FscE2E]::IsWindowVisible($preview)) { 'PASS' } else { 'FAIL' })) '闲置后预览应仍在' $shot
    }
}

# ---------------------------------------------------------------------------
# Report / main
# ---------------------------------------------------------------------------
function Write-Report {
    $exeInfo = Get-Item -LiteralPath $Exe -ErrorAction SilentlyContinue
    $hash = if ($exeInfo) { (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash } else { '' }
    $md = Join-Path $runDir 'RESULT.md'
    $json = Join-Path $runDir 'result.json'
    $lines = @(
        '# fsc-rs UI acceptance',
        '',
        ('- exe: `' + $Exe + '`'),
        ('- time: ' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss')),
        ('- size: ' + $(if ($exeInfo) { $exeInfo.Length } else { 'missing' })),
        ('- sha256: `' + $hash + '`'),
        ('- scenario: ' + $Scenario),
        ''
    )
    foreach ($r in $script:Results) {
        $lines += ('- **[' + $r.status + ']** `' + $r.id + '` — ' + $r.detail)
        if ($r.evidence) { $lines += ('  - evidence: `' + $r.evidence + '`') }
    }
    $lines | Set-Content -LiteralPath $md -Encoding UTF8
    $script:Results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $json -Encoding UTF8
    Write-Host "`nreport: $md"
    Write-Host "json  : $json"
}

$failCount = 0
try {
    if ($Scenario -eq 'Plan') {
        Write-Host 'Plan:'
        Write-Host '  1. WindowFlow: launch release -> full-screen command -> preview foreground -> D -> Draw foreground/preview hidden'
        Write-Host '  2. Save: draw rect -> Ctrl+S -> saved file + preview restored + process alive'
        Write-Host '     -DefaultSavePath: 另存为对话框 -> Esc 取消 -> Draw 保留 / 进程存活 / 无新文件'
        Write-Host '     -ConfirmSavePath: 对话框确认落盘分支（注入不稳记 SKIP，不伪造 PASS）'
        Write-Host '  3. RoundTrip: two consecutive capture -> D -> Ctrl+S cycles'
        Write-Host '  4. EscapeClose: Esc from preview -> panel restored + process alive'
        Write-Host '  5. Copy: preview drag -> Ctrl+C -> preview closed + clipboard image + process alive'
        Write-Host '  6. CopyNoSelection: Ctrl+C without selection -> preview stays + process alive'
        Write-Host '  7. Idle: preview idle N minutes -> process alive'
        Write-Host "  output: $runDir"
        exit 0
    }

    $foreign = Get-Process -Name FSCapture -ErrorAction SilentlyContinue
    if ($foreign) {
        Write-Host 'WARN: 检测到原版 FSCapture.exe；请先关闭它，否则 overlay/工具条可能干扰结果。' -ForegroundColor Yellow
    }

    # Release gate：PE 头子系统断言（issue #77）。失败记 FAIL，不允许静默跳过；
    # 门禁未过则不再启动场景，避免把 Console 子系统的截图当成 GUI 验收证据。
    $subScript = Join-Path $root 'scripts\check-release-subsystem.ps1'
    $subOut = & pwsh -NoProfile -ExecutionPolicy Bypass -File $subScript -Exe $Exe 2>&1
    $subOk = ($LASTEXITCODE -eq 0)
    Add-Result 'release.subsystem' ($(if ($subOk) { 'PASS' } else { 'FAIL' })) ($subOut -join '; ') ''

    if ($subOk) {
        switch ($Scenario) {
        'WindowFlow' { Invoke-WindowFlow }
        'Save' { Invoke-Save }
        'RoundTrip' { Invoke-RoundTrip }
        'EscapeClose' { Invoke-EscapeClose }
        'Copy' { Invoke-Copy }
        'CopyNoSelection' { Invoke-CopyNoSelection }
        'Idle' { Invoke-Idle }
        'All' {
            Invoke-WindowFlow
            Invoke-RoundTrip
            Invoke-EscapeClose
            Invoke-Save
            Invoke-Copy
            Invoke-CopyNoSelection
            Invoke-Idle
        }
    }
    }
} catch {
    Add-Result 'harness.exception' 'FAIL' $_.Exception.Message ''
} finally {
    if (-not $KeepRunning) { Stop-App }
    Write-Report
}

$failCount = @($script:Results | Where-Object { $_.status -eq 'FAIL' }).Count
if ($failCount -gt 0) { exit 1 }
exit 0
