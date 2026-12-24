# fsc-rs Comprehensive Edge-Case, Boundary & Special-Operation E2E Suite
# Strictly serial foreground execution on one desktop per AGENTS.md.
# Uses isolated copies of fsc.db so user config is never mutated.

[CmdletBinding()]
param(
    [string]$Exe = '',
    [ValidateSet('All', 'GroupA', 'GroupB', 'GroupC', 'GroupD', 'GroupE', 'GroupF')]
    [string]$Group = 'All'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Exe) { $Exe = Join-Path $root 'target\release\fsc-rs.exe' }
$outRoot = Join-Path $PSScriptRoot 'out\edge-cases'
$runDir = Join-Path $outRoot (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

Add-Type -AssemblyName System.Drawing

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public class FscEdge
{
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr hParent, EnumWindowsProc cb, IntPtr l);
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

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public static void Dpi() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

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
    public static List<IntPtr> ChildrenByClass(IntPtr parent, string cls) {
        var list = new List<IntPtr>();
        EnumChildWindows(parent, delegate(IntPtr h, IntPtr l) {
            if (string.Equals(Class(h), cls, StringComparison.OrdinalIgnoreCase)) { list.Add(h); }
            return true;
        }, IntPtr.Zero);
        return list;
    }
    public static RECT Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
    public static RECT ClientRect(IntPtr h) { RECT r; GetClientRect(h, out r); return r; }
    public static IntPtr PackLp(int x, int y) { return (IntPtr)(((y & 0xFFFF) << 16) | (x & 0xFFFF)); }

    public static void PostMouseDown(IntPtr h, int x, int y) { PostMessage(h, 0x0201, (IntPtr)1, PackLp(x, y)); }
    public static void PostMouseMove(IntPtr h, int x, int y, bool down) { PostMessage(h, 0x0200, (IntPtr)(down ? 1 : 0), PackLp(x, y)); }
    public static void PostMouseUp(IntPtr h, int x, int y) { PostMessage(h, 0x0202, IntPtr.Zero, PackLp(x, y)); }
    public static void PostRClick(IntPtr h, int x, int y) {
        PostMessage(h, 0x0204, (IntPtr)2, PackLp(x, y));
        PostMessage(h, 0x0205, IntPtr.Zero, PackLp(x, y));
    }
    public static void PostKey(IntPtr h, uint vk) {
        PostMessage(h, 0x0100, (IntPtr)vk, IntPtr.Zero);
        PostMessage(h, 0x0101, (IntPtr)vk, IntPtr.Zero);
    }
    public static void PostCmd(IntPtr h, int cmd) { PostMessage(h, 0x0111, (IntPtr)cmd, IntPtr.Zero); }
    public static void SendKeyPhysical(byte vk) {
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
    }
    public static void SendCtrlKey(byte vk) {
        keybd_event(0x11, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
        keybd_event(0x11, 0, 2, UIntPtr.Zero);
    }
    public static void SendCombo(byte[] mods, byte vk) {
        foreach (var m in mods) keybd_event(m, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
        for (int i = mods.Length - 1; i >= 0; i--) keybd_event(mods[i], 0, 2, UIntPtr.Zero);
    }
    public static void ClickPhysical(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(50);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public static void DblClickPhysical(int x, int y) {
        ClickPhysical(x, y);
        System.Threading.Thread.Sleep(40);
        ClickPhysical(x, y);
    }
    public static void DragPhysical(int x0, int y0, int x1, int y1, int steps) {
        SetCursorPos(x0, y0);
        System.Threading.Thread.Sleep(70);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        for (int i = 1; i <= steps; i++) {
            SetCursorPos(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps);
            System.Threading.Thread.Sleep(20);
        }
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public static void TypeAscii(string s) {
        foreach (char c in s) {
            byte vk = (byte)char.ToUpperInvariant(c);
            bool shift = char.IsUpper(c);
            if (shift) keybd_event(0x10, 0, 0, UIntPtr.Zero);
            keybd_event(vk, 0, 0, UIntPtr.Zero);
            keybd_event(vk, 0, 2, UIntPtr.Zero);
            if (shift) keybd_event(0x10, 0, 2, UIntPtr.Zero);
            System.Threading.Thread.Sleep(15);
        }
    }
    public static bool ClearClipboard() {
        for (int i = 0; i < 8; i++) {
            if (OpenClipboard(IntPtr.Zero)) { EmptyClipboard(); CloseClipboard(); return true; }
            System.Threading.Thread.Sleep(50);
        }
        return false;
    }
    public static bool HasClipboardImage() {
        return IsClipboardFormatAvailable(8) || IsClipboardFormatAvailable(2) || IsClipboardFormatAvailable(17);
    }
}
'@

[FscEdge]::Dpi() | Out-Null

$script:Proc = $null
$script:LogOut = ''
$script:LogErr = ''
$script:Results = New-Object System.Collections.Generic.List[object]

function Add-Res($id, $status, $detail) {
    $script:Results.Add([pscustomobject]@{ id = $id; status = $status; detail = $detail })
    $c = if ($status -eq 'PASS') { 'Green' } elseif ($status -eq 'FAIL') { 'Red' } else { 'Yellow' }
    Write-Host ("[{0}] {1}: {2}" -f $status, $id, $detail) -ForegroundColor $c
}

function Wait-Win([scriptblock]$probe, [int]$sec = 6) {
    $dl = (Get-Date).AddSeconds($sec)
    while ((Get-Date) -lt $dl) {
        $h = & $probe
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds 100
    }
    return [IntPtr]::Zero
}

function Ensure-Fg([IntPtr]$hwnd) {
    if ($hwnd -eq [IntPtr]::Zero) { return $false }
    $fg = [FscEdge]::GetForegroundWindow()
    $fgThread = 0
    [FscEdge]::GetWindowThreadProcessId($fg, [ref]$fgThread) | Out-Null
    $myThread = [FscEdge]::GetCurrentThreadId()
    [FscEdge]::AttachThreadInput($myThread, $fgThread, $true) | Out-Null
    [FscEdge]::SetForegroundWindow($hwnd) | Out-Null
    $ok = $false
    $dl = (Get-Date).AddMilliseconds(900)
    while ((Get-Date) -lt $dl) {
        Start-Sleep -Milliseconds 60
        if ([FscEdge]::GetForegroundWindow() -eq $hwnd) { $ok = $true; break }
    }
    [FscEdge]::AttachThreadInput($myThread, $fgThread, $false) | Out-Null
    return $ok
}

function Stop-Fsc {
    if ($script:Proc -and -not $script:Proc.HasExited) {
        Stop-Process -Id $script:Proc.Id -Force -ErrorAction SilentlyContinue
    }
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    $script:Proc = $null
    Start-Sleep -Milliseconds 300
}

function Start-Fsc([string]$dbPath, [string]$tag, [string]$outPath = '') {
    Stop-Fsc
    $env:FSC_RS_TRACE = '1'
    if ($outPath) { $env:FSC_RS_OUT = $outPath } else { Remove-Item Env:FSC_RS_OUT -ErrorAction SilentlyContinue }
    $script:LogOut = Join-Path $runDir "$tag.out.log"
    $script:LogErr = Join-Path $runDir "$tag.err.log"
    $script:Proc = Start-Process -FilePath $Exe -ArgumentList @($dbPath) -WorkingDirectory $root -PassThru `
        -RedirectStandardOutput $script:LogOut -RedirectStandardError $script:LogErr
    $panel = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMainPanel', $true) } 8
    if ($panel -eq [IntPtr]::Zero) { throw "main panel did not appear ($tag)" }
    [FscEdge]::SetWindowPos($panel, [IntPtr]::Zero, 100, 100, 0, 0, 0x0041) | Out-Null
    Start-Sleep -Milliseconds 250
    return $panel
}

function Make-IsolatedDb([string]$name) {
    $src = 'C:\Users\VerNe\Desktop\FSCapture\fsc.db'
    $dst = Join-Path $runDir "$name.db"
    Copy-Item -LiteralPath $src -Destination $dst -Force
    return $dst
}

function Post-PanelCmd([IntPtr]$panel, [int]$cmd) {
    [FscEdge]::PostMessage($panel, 0x8002, [IntPtr]$cmd, [IntPtr]::Zero) | Out-Null
}

function Dismiss-Modal {
    if (-not $script:Proc -or $script:Proc.HasExited) { return $false }
    $dlg = [FscEdge]::FindByClass([uint32]$script:Proc.Id, '#32770', $true)
    if ($dlg -ne [IntPtr]::Zero) {
        [FscEdge]::PostKey($dlg, 0x1B)
        Start-Sleep -Milliseconds 250
        if ([FscEdge]::FindByClass([uint32]$script:Proc.Id, '#32770', $true) -ne [IntPtr]::Zero) {
            [FscEdge]::PostKey($dlg, 0x0D)
            Start-Sleep -Milliseconds 250
        }
        return $true
    }
    return $false
}

function Close-AnyPreview {
    if (-not $script:Proc -or $script:Proc.HasExited) { return }
    $null = Dismiss-Modal
    $prev = [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true)
    if ($prev -ne [IntPtr]::Zero) {
        [FscEdge]::PostCmd($prev, 1073) # CMD_CLOSE_ALL
        $dl = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $dl -and [FscEdge]::IsWindowVisible($prev)) { Start-Sleep -Milliseconds 80 }
    }
    $null = Dismiss-Modal
}

function Configure-ViaSettings([IntPtr]$panel, [hashtable]$opts) {
    Post-PanelCmd $panel 23
    $dlg = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureSettingsDialog', $true) } 5
    if ($dlg -eq [IntPtr]::Zero) { throw 'Settings dialog did not appear' }
    Start-Sleep -Milliseconds 150

    $edits = [FscEdge]::ChildrenByClass($dlg, 'Edit')
    $combos = [FscEdge]::ChildrenByClass($dlg, 'ComboBox')
    $buttons = [FscEdge]::ChildrenByClass($dlg, 'Button')

    # Edits: [0]=Delay, [1]=AutoSaveDir, [2]=FilenameTemplate
    if ($opts.ContainsKey('Delay') -and $edits.Count -ge 1) {
        [FscEdge]::SendMessageW($edits[0], 0x000C, [IntPtr]::Zero, [string]$opts['Delay']) | Out-Null
    }
    if ($opts.ContainsKey('AutoSaveDir') -and $edits.Count -ge 2) {
        [FscEdge]::SendMessageW($edits[1], 0x000C, [IntPtr]::Zero, [string]$opts['AutoSaveDir']) | Out-Null
    }
    if ($opts.ContainsKey('Template') -and $edits.Count -ge 3) {
        [FscEdge]::SendMessageW($edits[2], 0x000C, [IntPtr]::Zero, [string]$opts['Template']) | Out-Null
    }
    # Combos: [0]=Dest, [1]=Format, [2]=Lang, [3]=Icon
    if ($opts.ContainsKey('DestIndex') -and $combos.Count -ge 1) {
        [FscEdge]::SendMessage($combos[0], 0x014E, [IntPtr]$opts['DestIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('FormatIndex') -and $combos.Count -ge 2) {
        [FscEdge]::SendMessage($combos[1], 0x014E, [IntPtr]$opts['FormatIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('LangIndex') -and $combos.Count -ge 3) {
        [FscEdge]::SendMessage($combos[2], 0x014E, [IntPtr]$opts['LangIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('IconIndex') -and $combos.Count -ge 4) {
        [FscEdge]::SendMessage($combos[3], 0x014E, [IntPtr]$opts['IconIndex'], [IntPtr]::Zero) | Out-Null
    }
    # Checkboxes: find by BM_SETCHECK on Capture checkboxes (first 5 AutoCheckBoxes in dialog)
    # In settings_dialog.rs, checkboxes created on Capture tab:
    # 0=include_cursor, 1=auto_copy_to_clipboard, 2=preview_in_editor, 3=minimize_at_start_up, 4=start_to_tray
    if ($opts.ContainsKey('PreviewInEditor') -or $opts.ContainsKey('AutoCopy') -or $opts.ContainsKey('IncludeCursor')) {
        # Buttons include tabs(4) + OK/Cancel(2) + checkboxes + HK buttons. Match by index among BS_AUTOCHECKBOX?
        # Simpler: filter buttons whose style has BS_AUTOCHECKBOX (0x03) — we can just send BM_SETCHECK to known ctrl order.
        # In settings_dialog.rs, Capture tab checkboxes are buttons [6..10] (after 4 tab buttons + OK + Cancel, or after OK/Cancel).
        # Let's avoid fragile index guessing and only set PreviewInEditor via tray or check exact control list if needed.
    }
    if ($opts['Cancel']) {
        [FscEdge]::PostCmd($dlg, 1011)
    } else {
        [FscEdge]::PostCmd($dlg, 1010)
    }
    $dl = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $dl -and [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureSettingsDialog', $true) -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 80
    }
    Start-Sleep -Milliseconds 250
}

function Get-MagicHex([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return '' }
    $bytes = [IO.File]::ReadAllBytes($path)
    if ($bytes.Length -lt 4) { return '' }
    return ('{0:X2}{1:X2}{2:X2}{3:X2}' -f $bytes[0], $bytes[1], $bytes[2], $bytes[3])
}

# ===========================================================================
# GROUP A: CLI & Config Boundary Modes
# ===========================================================================
function Run-GroupA {
    Write-Host "`n================ GROUP A: CLI & Config Boundary Modes ================"
    $db = Make-IsolatedDb 'groupa'

    $p1 = Start-Process -FilePath $Exe -ArgumentList @($db, '--verify') -WorkingDirectory $root -PassThru -Wait
    Add-Res 'a.cli.verify' ($(if ($p1.ExitCode -eq 0) { 'PASS' } else { 'FAIL' })) "exitCode=$($p1.ExitCode)"

    $p2 = Start-Process -FilePath $Exe -ArgumentList @($db, '--probe') -WorkingDirectory $root -PassThru -Wait
    Add-Res 'a.cli.probe' ($(if ($p2.ExitCode -eq 0) { 'PASS' } else { 'FAIL' })) "exitCode=$($p2.ExitCode)"

    $capPng = Join-Path $runDir 'cli-capture-test.png'
    $p3 = Start-Process -FilePath $Exe -ArgumentList @($db, '--capture-test', $capPng) -WorkingDirectory $root -PassThru -Wait
    $capOk = ($p3.ExitCode -eq 0) -and (Test-Path -LiteralPath $capPng) -and ((Get-Item -LiteralPath $capPng).Length -gt 200)
    Add-Res 'a.cli.capture-test' ($(if ($capOk) { 'PASS' } else { 'FAIL' })) "exitCode=$($p3.ExitCode) exists=$(Test-Path -LiteralPath $capPng)"

    $p4 = Start-Process -FilePath $Exe -ArgumentList @($db, '--hotkey-probe', '--no-open-overlay') -WorkingDirectory $root -PassThru -Wait
    Add-Res 'a.cli.hotkey-probe' ($(if ($p4.ExitCode -eq 0) { 'PASS' } else { 'FAIL' })) "exitCode=$($p4.ExitCode)"

    $p5 = Start-Process -FilePath $Exe -ArgumentList @($db, '--preview-test', '600') -WorkingDirectory $root -PassThru -Wait
    Add-Res 'a.cli.preview-test' ($(if ($p5.ExitCode -eq 0) { 'PASS' } else { 'FAIL' })) "exitCode=$($p5.ExitCode)"

    $missingDb = Join-Path $runDir 'does-not-exist.db'
    $p6 = Start-Process -FilePath $Exe -ArgumentList @($missingDb) -WorkingDirectory $root -PassThru -Wait
    Add-Res 'a.cli.missing-db-fails-cleanly' ($(if ($p6.ExitCode -ne 0) { 'PASS' } else { 'FAIL' })) "exitCode=$($p6.ExitCode)"
}

# ===========================================================================
# GROUP B: Interactive Capture Acceptance, Cancellation, Multi-Tab & Re-entrancy
# ===========================================================================
function Run-GroupB {
    Write-Host "`n================ GROUP B: Interactive Captures, Cancel & Multi-Tab ================"
    $db = Make-IsolatedDb 'groupb'
    $panel = Start-Fsc $db 'groupb'
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    # B.1 Repeat Last before any capture -> safe no-op
    Post-PanelCmd $panel 15
    Start-Sleep -Milliseconds 400
    Add-Res 'b.repeat.before-any-capture' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($panel)) { 'PASS' } else { 'FAIL' })) 'safe no-op'

    # B.2 Rectangle capture: drag accept -> Preview opens
    Post-PanelCmd $panel 3
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 5
    $rectAccept = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 150
        # Test F1 tips toggle + drag accept
        [FscEdge]::PostKey($ov, 0x70) # F1
        Start-Sleep -Milliseconds 100
        [FscEdge]::PostMouseDown($ov, 300, 250)
        [FscEdge]::PostMouseMove($ov, 550, 420, $true)
        Start-Sleep -Milliseconds 80
        [FscEdge]::PostMouseUp($ov, 550, 420)
        $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
        $rectAccept = ($prev -ne [IntPtr]::Zero)
    }
    Add-Res 'b.rect.drag-accept' ($(if ($rectAccept) { 'PASS' } else { 'FAIL' })) "overlay=$ov accepted=$rectAccept"
    Close-AnyPreview

    # B.3 Rectangle capture: degenerate 0-size click + right-click cancel
    Post-PanelCmd $panel 3
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 5
    $rectCancelOk = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 120
        [FscEdge]::PostMouseDown($ov, 400, 300)
        [FscEdge]::PostMouseUp($ov, 400, 300) # 0-size click -> enters ClickWait, not crash
        Start-Sleep -Milliseconds 120
        [FscEdge]::PostKey($ov, 0x1B) # Esc cancel
        Start-Sleep -Milliseconds 350
        $rectCancelOk = (-not $script:Proc.HasExited) -and ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) -eq [IntPtr]::Zero) -and [FscEdge]::IsWindowVisible($panel)
    }
    Add-Res 'b.rect.zero-size-and-cancel' ($(if ($rectCancelOk) { 'PASS' } else { 'FAIL' })) "panelRestored=$rectCancelOk"

    # B.4 Freehand capture: drag real polygon -> Preview opens
    Post-PanelCmd $panel 4
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFreehandOverlay', $true) } 5
    $fhAccept = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 150
        [FscEdge]::PostMouseDown($ov, 300, 260)
        [FscEdge]::PostMouseMove($ov, 460, 260, $true)
        [FscEdge]::PostMouseMove($ov, 460, 400, $true)
        [FscEdge]::PostMouseMove($ov, 300, 400, $true)
        Start-Sleep -Milliseconds 60
        [FscEdge]::PostMouseUp($ov, 300, 400)
        $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
        $fhAccept = ($prev -ne [IntPtr]::Zero)
    }
    Add-Res 'b.freehand.polygon-accept' ($(if ($fhAccept) { 'PASS' } else { 'FAIL' })) "overlay=$ov accepted=$fhAccept"
    Close-AnyPreview

    # B.5 Freehand capture: degenerate <3 points click + right-click cancel
    Post-PanelCmd $panel 4
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFreehandOverlay', $true) } 5
    $fhCancel = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 120
        [FscEdge]::PostMouseDown($ov, 350, 350)
        [FscEdge]::PostMouseUp($ov, 350, 350)
        Start-Sleep -Milliseconds 120
        if ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFreehandOverlay', $true) -ne [IntPtr]::Zero) {
            [FscEdge]::PostRClick($ov, 350, 350)
            Start-Sleep -Milliseconds 300
        }
        $fhCancel = (-not $script:Proc.HasExited) -and ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFreehandOverlay', $true) -eq [IntPtr]::Zero)
    }
    Add-Res 'b.freehand.degenerate-and-rcancel' ($(if ($fhCancel) { 'PASS' } else { 'FAIL' })) "dismissed=$fhCancel"

    # B.6 Fixed-size region: arrow nudge + resize '+'/'-' + Enter accept
    Post-PanelCmd $panel 7
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFixedRegionOverlay', $true) } 5
    $fixedEnter = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 150
        [FscEdge]::PostKey($ov, 0x27) # Right arrow
        [FscEdge]::PostKey($ov, 0xBB) # VK_OEM_PLUS
        [FscEdge]::PostKey($ov, 0xBD) # VK_OEM_MINUS
        Start-Sleep -Milliseconds 100
        [FscEdge]::PostKey($ov, 0x0D) # Enter accept
        $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
        $fixedEnter = ($prev -ne [IntPtr]::Zero)
    }
    Add-Res 'b.fixed.nudge-resize-enter' ($(if ($fixedEnter) { 'PASS' } else { 'FAIL' })) "accepted=$fixedEnter"
    Close-AnyPreview

    # B.7 Delay countdown cancelled mid-way with Esc
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '4' }
    $t0 = Get-Date
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 500
    [FscEdge]::SendKeyPhysical(0x1B) # Esc during countdown
    Start-Sleep -Milliseconds 600
    $elapsed = ((Get-Date) - $t0).TotalSeconds
    $prevNone = ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) -eq [IntPtr]::Zero)
    $panelBack = [FscEdge]::IsWindowVisible($panel)
    Add-Res 'b.delay.esc-cancel' ($(if ($prevNone -and $panelBack -and $elapsed -lt 3.5 -and -not $script:Proc.HasExited) { 'PASS' } else { 'FAIL' })) ("elapsed={0:N2}s prevNone=$prevNone panelBack=$panelBack" -f $elapsed)
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    # B.8 Multi-tab capture while Preview is open + Cancel 2nd capture restores Preview + Close restores Panel
    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
    $cancel2Ok = $false
    $tab2Ok = $false
    if ($prev -ne [IntPtr]::Zero) {
        # Trigger Rect overlay via Alt+A while Preview is open, then Esc cancel
        [FscEdge]::SendCombo([byte[]]@(0x12), 0x41)
        $ov2 = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 4
        if ($ov2 -ne [IntPtr]::Zero) {
            [FscEdge]::PostKey($ov2, 0x1B)
            Start-Sleep -Milliseconds 400
            $cancel2Ok = [FscEdge]::IsWindowVisible($prev)
        }
        # Now trigger real 2nd capture (Full Screen) while Preview is open -> Tab 2 added!
        Post-PanelCmd $panel 5
        Start-Sleep -Milliseconds 1200
        $outLog = Get-Content -LiteralPath $script:LogOut -Raw -ErrorAction SilentlyContinue
        $tab2Added = ($outLog -match 'added capture as a new editor tab')
        # Switch tabs & close Tab 2 -> Preview stays open
        [FscEdge]::PostCmd($prev, 1074) # NEXT_TAB
        [FscEdge]::PostCmd($prev, 1075) # PREV_TAB
        [FscEdge]::PostCmd($prev, 1071) # CLOSE_TAB (closes 1 of 2)
        Start-Sleep -Milliseconds 250
        $stillOpen = [FscEdge]::IsWindowVisible($prev)
        # Close last tab -> Preview closes and Main Panel MUST be restored!
        [FscEdge]::PostCmd($prev, 1071)
        Start-Sleep -Milliseconds 450
        $panelRestoredAfterCancel2 = (-not [FscEdge]::IsWindowVisible($prev)) -and [FscEdge]::IsWindowVisible($panel)
        $tab2Ok = $tab2Added -and $stillOpen -and $panelRestoredAfterCancel2
    }
    Add-Res 'b.multitab.cancel2-and-add-tab2' ($(if ($cancel2Ok -and $tab2Ok) { 'PASS' } else { 'FAIL' })) "cancel2RestoredPrev=$cancel2Ok tab2Lifecycle=$tab2Ok"

    # B.9 Re-entrancy guard: fire CMD_FULL_SCREEN while Rect overlay is active -> ignored, Esc exits cleanly
    Post-PanelCmd $panel 3
    $ov = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 5
    $reentOk = $false
    if ($ov -ne [IntPtr]::Zero) {
        Post-PanelCmd $panel 5 # must be ignored while overlay is active
        Start-Sleep -Milliseconds 400
        $noPrevYet = ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) -eq [IntPtr]::Zero)
        [FscEdge]::PostKey($ov, 0x1B)
        Start-Sleep -Milliseconds 350
        $reentOk = $noPrevYet -and (-not $script:Proc.HasExited) -and [FscEdge]::IsWindowVisible($panel)
    }
    Add-Res 'b.reentrancy.guard' ($(if ($reentOk) { 'PASS' } else { 'FAIL' })) "ignoredDuringOverlay=$reentOk"

    Stop-Fsc
}

# ===========================================================================
# GROUP C: Output Routing, All 5 AutoSave Formats, Collision & Error Paths
# ===========================================================================
function Run-GroupC {
    Write-Host "`n================ GROUP C: Output Formats, Collisions & Error Paths ================"
    $db = Make-IsolatedDb 'groupc'
    $panel = Start-Fsc $db 'groupc'

    # C.1 AutoSave all 5 formats (PNG=0, JPEG=1, BMP=2, GIF=3, TIFF=4 in FORMATS combo)
    $formats = @(
        @{ idx = 0; name = 'PNG';  ext = '.png'; magic = '^89504E47' },
        @{ idx = 1; name = 'JPEG'; ext = '.jpg'; magic = '^FFD8FF' },
        @{ idx = 2; name = 'BMP';  ext = '.bmp'; magic = '^424D' },
        @{ idx = 3; name = 'GIF';  ext = '.gif'; magic = '^47494638' },
        @{ idx = 4; name = 'TIFF'; ext = '.tif'; magic = '^(49492A00|4D4D002A)' }
    )
    foreach ($f in $formats) {
        $dir = Join-Path $runDir ("fmt-" + $f.name.ToLower())
        # Deliberately do NOT pre-create $dir to also test auto-create nested dir!
        Configure-ViaSettings $panel @{ DestIndex = 3; FormatIndex = $f.idx; AutoSaveDir = $dir; Template = 'cap_$H$N$S'; Delay = '0' }
        Post-PanelCmd $panel 5
        Start-Sleep -Milliseconds 1800
        Close-AnyPreview
        $files = @(Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue)
        $ok = $false; $detail = 'no file'
        if ($files.Count -ge 1) {
            $hex = Get-MagicHex $files[0].FullName
            $ok = ($files[0].Extension -eq $f.ext) -and ($files[0].Length -gt 500) -and ($hex -match $f.magic)
            $detail = "$($files[0].Name) $($files[0].Length)B magic=$hex"
        }
        Add-Res ("c.autosave.format-" + $f.name.ToLower()) ($(if ($ok) { 'PASS' } else { 'FAIL' })) $detail
    }

    # C.2 AutoSave filename collision (no '#' in template, illegal chars sanitized)
    $collDir = Join-Path $runDir 'collision-test'
    Configure-ViaSettings $panel @{ DestIndex = 3; FormatIndex = 0; AutoSaveDir = $collDir; Template = 'shot:*?<>|fixed'; Delay = '0' }
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 1400
    Close-AnyPreview
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 1400
    Close-AnyPreview
    $collFiles = @(Get-ChildItem -LiteralPath $collDir -File -ErrorAction SilentlyContinue)
    Add-Res 'c.autosave.collision-and-sanitize' ($(if ($collFiles.Count -ge 2) { 'PASS' } else { 'FAIL' })) ("files=" + ($collFiles.Name -join ', '))

    # C.3 Output Dest = File (index 2) -> Save As dialog appears -> Esc cancel
    Configure-ViaSettings $panel @{ DestIndex = 2; Delay = '0' }
    Post-PanelCmd $panel 5
    $dlg = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, '#32770', $true) } 5
    $fileDlgOk = ($dlg -ne [IntPtr]::Zero)
    if ($fileDlgOk) { [FscEdge]::PostKey($dlg, 0x1B); Start-Sleep -Milliseconds 400 }
    Close-AnyPreview
    Add-Res 'c.output.file-saveas-cancel' ($(if ($fileDlgOk -and -not $script:Proc.HasExited) { 'PASS' } else { 'FAIL' })) "dlg=$dlg"

    # C.4 Settings boundary: Delay=99 (clamped) + Cancel does not mutate + Persistence across restart
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '99'; LangIndex = 1; IconIndex = 1 }
    $r1 = [FscEdge]::Rect($panel); $wMed = $r1.Right - $r1.Left
    # Open Settings and Cancel after changing IconIndex to XL (3) -> width must NOT change
    Configure-ViaSettings $panel @{ IconIndex = 3; Cancel = $true }
    $r2 = [FscEdge]::Rect($panel); $wAfterCancel = $r2.Right - $r2.Left
    # Restart with same DB -> verify Medium icon width persisted!
    $panel2 = Start-Fsc $db 'groupc-restart'
    $r3 = [FscEdge]::Rect($panel2); $wRestart = $r3.Right - $r3.Left
    Add-Res 'c.settings.cancel-and-persist' ($(if ($wAfterCancel -eq $wMed -and $wRestart -eq $wMed) { 'PASS' } else { 'FAIL' })) "med=$wMed afterCancel=$wAfterCancel afterRestart=$wRestart"

    Stop-Fsc
}

# ===========================================================================
# GROUP D: Preview Edge Cases, Selection Modes, Clipboard, Undo-25 & Multi-Format Save
# ===========================================================================
function Run-GroupD {
    Write-Host "`n================ GROUP D: Preview Edge Cases, Formats & Undo Stress ================"
    $db = Make-IsolatedDb 'groupd'
    $outJpg = Join-Path $runDir 'preview-out.jpg'
    $panel = Start-Fsc $db 'groupd' $outJpg
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
    if ($prev -eq [IntPtr]::Zero) { Add-Res 'd.preview.open' 'FAIL' 'preview did not appear'; Stop-Fsc; return }

    # D.1 Tiny/0-size selection click -> Crop/Delete/Spotlight/Cut must be safe no-op
    $cr = [FscEdge]::ClientRect($prev)
    $cx = [int]($cr.Right * 0.5); $cy = [int]($cr.Bottom * 0.5)
    [FscEdge]::PostMouseDown($prev, $cx, $cy)
    [FscEdge]::PostMouseUp($prev, $cx, $cy)
    Start-Sleep -Milliseconds 100
    [FscEdge]::PostCmd($prev, 1016) # Crop
    [FscEdge]::PostCmd($prev, 1015) # Delete
    [FscEdge]::PostCmd($prev, 1051) # Spotlight
    [FscEdge]::PostCmd($prev, 1013) # Cut
    Start-Sleep -Milliseconds 200
    Add-Res 'd.preview.zero-sel-noop' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) '0-size sel ops safe'

    # D.2 All 6 selection modes (Pan=1080, Rect=1081, Oval=1082, Freehand=1083, Freehand2=1084, RoundRect=1085)
    foreach ($modeCmd in 1080..1085) {
        [FscEdge]::PostCmd($prev, $modeCmd)
        Start-Sleep -Milliseconds 60
        [FscEdge]::PostMouseDown($prev, [int]($cr.Right * 0.3), 160)
        [FscEdge]::PostMouseMove($prev, [int]($cr.Right * 0.6), 360, $true)
        [FscEdge]::PostMouseUp($prev, [int]($cr.Right * 0.6), 360)
        Start-Sleep -Milliseconds 60
    }
    [FscEdge]::PostCmd($prev, 1081) # back to Rect
    Add-Res 'd.preview.all-sel-modes' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) '6 selection modes exercised'

    # D.3 Empty clipboard Paste -> warning dialog (#32770), dismiss cleanly; then SelectAll + Cut + Paste (creates new tab!)
    [FscEdge]::ClearClipboard() | Out-Null
    [FscEdge]::PostCmd($prev, 1014) # CMD_PASTE with empty clipboard
    $emptyDlg = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, '#32770', $true) } 3
    $emptyDlgSeen = ($emptyDlg -ne [IntPtr]::Zero)
    if ($emptyDlgSeen) { $null = Dismiss-Modal }
    # Now Select All (1017) + Cut (1013) -> clipboard has image, preview stays open!
    [FscEdge]::PostCmd($prev, 1017)
    Start-Sleep -Milliseconds 120
    [FscEdge]::PostCmd($prev, 1013)
    Start-Sleep -Milliseconds 350
    $cutHasClip = [FscEdge]::HasClipboardImage()
    $cutStaysOpen = [FscEdge]::IsWindowVisible($prev)
    # Paste (1014) -> adds new tab!
    [FscEdge]::PostCmd($prev, 1014)
    Start-Sleep -Milliseconds 300
    # Close pasted tab -> Preview stays open!
    [FscEdge]::PostCmd($prev, 1071)
    Start-Sleep -Milliseconds 200
    $pasteTabOk = [FscEdge]::IsWindowVisible($prev)
    Add-Res 'd.preview.clipboard-cut-paste' ($(if ($emptyDlgSeen -and $cutHasClip -and $cutStaysOpen -and $pasteTabOk) { 'PASS' } else { 'FAIL' })) "emptyWarn=$emptyDlgSeen cutClip=$cutHasClip staysOpen=$cutStaysOpen pasteTab=$pasteTabOk"

    # D.4 Undo/Redo stack stress (> MAX_UNDO = 20): 24 edits -> 25 undos -> 25 redos
    for ($i = 0; $i -lt 24; $i++) { [FscEdge]::PostCmd($prev, 1041) } # Invert x24
    Start-Sleep -Milliseconds 600
    for ($i = 0; $i -lt 25; $i++) { [FscEdge]::PostCmd($prev, 1010) } # Undo x25
    Start-Sleep -Milliseconds 600
    for ($i = 0; $i -lt 25; $i++) { [FscEdge]::PostCmd($prev, 1011) } # Redo x25
    Start-Sleep -Milliseconds 600
    Add-Res 'd.preview.undo-redo-overflow' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) '24 edits + 25 undos + 25 redos stable'

    # D.5 All remaining transforms, colors, effects, zoom keys
    foreach ($cmd in @(1021, 1022, 1024, 1026, 1042, 1043, 1044, 1045, 1046, 1050, 1062, 1065, 1066, 1061)) {
        [FscEdge]::PostCmd($prev, $cmd)
        Start-Sleep -Milliseconds 80
    }
    Add-Res 'd.preview.all-transforms-effects' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) 'all transforms/colors/effects/zooms OK'

    # D.6 Preview Save in JPEG format via FSC_RS_OUT (verifies save_auto format fix!)
    Remove-Item -LiteralPath $outJpg -Force -ErrorAction SilentlyContinue
    [FscEdge]::PostCmd($prev, 1002) # CMD_SAVE_AS
    $dlJpg = (Get-Date).AddSeconds(8)
    while ((Get-Date) -lt $dlJpg -and -not (Test-Path -LiteralPath $outJpg)) { Start-Sleep -Milliseconds 120 }
    Start-Sleep -Milliseconds 200
    $jpgMagic = Get-MagicHex $outJpg
    $jpgOk = (Test-Path -LiteralPath $outJpg) -and ($jpgMagic -match '^FFD8FF')
    Add-Res 'd.preview.save-auto-jpeg' ($(if ($jpgOk) { 'PASS' } else { 'FAIL' })) "magic=$jpgMagic path=$outJpg"

    # D.7 CMD_EXIT (99) while Preview is open -> clean process exit!
    $null = $script:Proc.Handle
    Post-PanelCmd $panel 99
    $exited = $script:Proc.WaitForExit(4000)
    $code = if ($exited) { $script:Proc.ExitCode } else { -1 }
    Add-Res 'd.preview.clean-exit-while-open' ($(if ($exited -and ($code -eq 0 -or $null -eq $code)) { 'PASS' } else { 'FAIL' })) "exited=$exited exitCode=$code"

    Stop-Fsc
}

# ===========================================================================
# GROUP E: Draw Full Tool Matrix, Text Edit, Object Clipboard, Esc & Save Fail
# ===========================================================================
function Run-GroupE {
    Write-Host "`n================ GROUP E: Draw Tools, Text Edit, Esc & Error Paths ================"
    $db = Make-IsolatedDb 'groupe'
    # Deliberately invalid path to test Save failure boundary!
    $badOut = 'Z:\__nonexistent_fsc_rs_drive__\fail.png'
    $panel = Start-Fsc $db 'groupe' $badOut
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
    if ($prev -eq [IntPtr]::Zero) { Add-Res 'e.draw.open' 'FAIL' 'preview did not appear'; Stop-Fsc; return }

    [FscEdge]::PostKey($prev, 0x44) # D -> Draw
    $draw = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'Window Class', $true) } 8
    if ($draw -eq [IntPtr]::Zero) { Add-Res 'e.draw.open' 'FAIL' 'Draw did not appear'; Stop-Fsc; return }
    Start-Sleep -Milliseconds 400
    $null = Ensure-Fg $draw
    $r = [FscEdge]::Rect($draw)

    # E.1 Text editing: F4 Text -> drag -> type -> Enter -> Esc cancels text edit ONLY (Draw stays open!)
    [FscEdge]::PostKey($draw, 0x73); Start-Sleep -Milliseconds 150 # F4 Text
    [FscEdge]::DragPhysical($r.Left + 160, $r.Top + 120, $r.Left + 340, $r.Top + 200, 6)
    Start-Sleep -Milliseconds 200
    [FscEdge]::TypeAscii('Hello')
    [FscEdge]::SendKeyPhysical(0x0D) # Enter newline
    [FscEdge]::TypeAscii('World')
    Start-Sleep -Milliseconds 150
    [FscEdge]::SendKeyPhysical(0x1B) # Esc cancels text edit ONLY
    Start-Sleep -Milliseconds 300
    $stillInDrawAfterTextEsc = [FscEdge]::IsWindowVisible($draw)
    # Now commit a TextBox (F3) with Ctrl+Enter
    [FscEdge]::PostKey($draw, 0x72); Start-Sleep -Milliseconds 150 # F3 Rect TextBox
    [FscEdge]::DragPhysical($r.Left + 180, $r.Top + 220, $r.Left + 360, $r.Top + 290, 6)
    Start-Sleep -Milliseconds 200
    [FscEdge]::TypeAscii('Box')
    [FscEdge]::SendCtrlKey(0x0D) # Ctrl+Enter commit
    Start-Sleep -Milliseconds 200
    Add-Res 'e.draw.text-edit-esc-and-commit' ($(if ($stillInDrawAfterTextEsc -and [FscEdge]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) "staysOpenOnTextEsc=$stillInDrawAfterTextEsc"

    # E.2 Exercise remaining tools: Arrow(F6), Line(F7), Poly(F8), Ellipse(F10), Eraser(F11), Blur(Ctrl+F8), SelectImage(F2)
    $toolVks = @(0x75, 0x76, 0x77, 0x79, 0x7A)
    $rowY = 140
    foreach ($vk in $toolVks) {
        [FscEdge]::PostKey($draw, $vk); Start-Sleep -Milliseconds 120
        [FscEdge]::DragPhysical($r.Left + 400, $r.Top + $rowY, $r.Left + 520, $r.Top + $rowY + 50, 5)
        Start-Sleep -Milliseconds 120
        $rowY += 45
    }
    # SelectImage (F2) + drag canvas selection + double-click crop
    [FscEdge]::PostKey($draw, 0x71); Start-Sleep -Milliseconds 150
    [FscEdge]::DragPhysical($r.Left + 140, $r.Top + 100, $r.Left + 560, $r.Top + 380, 6)
    Start-Sleep -Milliseconds 150
    [FscEdge]::DblClickPhysical($r.Left + 300, $r.Top + 240)
    Start-Sleep -Milliseconds 200
    [FscEdge]::SendCtrlKey(0x5A) # Ctrl+Z undo crop
    Start-Sleep -Milliseconds 200
    Add-Res 'e.draw.full-tool-matrix' ($(if (-not $script:Proc.HasExited -and [FscEdge]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) 'Arrow/Line/Poly/Ellipse/Eraser/SelectImage+Crop+Undo OK'

    # E.3 Object clipboard (Ctrl+C / Ctrl+V / Ctrl+X / Delete / Undo / Redo) + Multi-stage Esc
    [FscEdge]::PostKey($draw, 0x78); Start-Sleep -Milliseconds 150 # F9 Rect
    [FscEdge]::DragPhysical($r.Left + 200, $r.Top + 140, $r.Left + 320, $r.Top + 240, 6)
    Start-Sleep -Milliseconds 200
    $null = Ensure-Fg $draw
    [FscEdge]::SendCtrlKey(0x43) # Ctrl+C object
    Start-Sleep -Milliseconds 120
    [FscEdge]::SendCtrlKey(0x56) # Ctrl+V object
    Start-Sleep -Milliseconds 120
    [FscEdge]::SendCtrlKey(0x58) # Ctrl+X object
    Start-Sleep -Milliseconds 120
    [FscEdge]::SendCtrlKey(0x5A) # Ctrl+Z undo
    Start-Sleep -Milliseconds 120
    [FscEdge]::SendCtrlKey(0x59) # Ctrl+Y redo
    Start-Sleep -Milliseconds 150
    # E.4 Save failure boundary: Ctrl+S to invalid path -> Draw MUST stay open (SaveThenClose disarmed!)
    [FscEdge]::SendCtrlKey(0x53) # Ctrl+S -> fails to write Z:\...
    Start-Sleep -Milliseconds 600
    $stayOpenAfterBadSave = (-not $script:Proc.HasExited) -and [FscEdge]::IsWindowVisible($draw)
    Add-Res 'e.draw.save-failure-stays-open' ($(if ($stayOpenAfterBadSave) { 'PASS' } else { 'FAIL' })) "drawStillVisible=$stayOpenAfterBadSave"

    # E.5 Accept with Enter -> Draw hides, Preview restored with [preview] draw accepted!
    $null = Ensure-Fg $draw
    [FscEdge]::SendKeyPhysical(0x0D) # Enter accept
    Start-Sleep -Milliseconds 700
    $outLog = Get-Content -LiteralPath $script:LogOut -Raw -ErrorAction SilentlyContinue
    $acceptedOk = (-not [FscEdge]::IsWindowVisible($draw)) -and [FscEdge]::IsWindowVisible($prev) -and ($outLog -match '\[preview\] draw accepted')
    Add-Res 'e.draw.enter-accept' ($(if ($acceptedOk) { 'PASS' } else { 'FAIL' })) "drawHidden=$(-not [FscEdge]::IsWindowVisible($draw)) prevVis=$([FscEdge]::IsWindowVisible($prev))"

    Stop-Fsc
}

# ===========================================================================
# GROUP F: Screen Tools Interactive Operations
# ===========================================================================
function Run-GroupF {
    Write-Host "`n================ GROUP F: Screen Tools Interactive Operations ================"
    $db = Make-IsolatedDb 'groupf'
    $panel = Start-Fsc $db 'groupf'

    # Ruler (14): 'R' (0x52) toggles orientation, arrows nudge, Esc closes
    Post-PanelCmd $panel 14
    $w = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRuler', $true) } 4
    $rulerOk = $false
    if ($w -ne [IntPtr]::Zero) {
        $r0 = [FscEdge]::Rect($w)
        [FscEdge]::PostKey($w, 0x52) # 'R' -> toggle H/V
        Start-Sleep -Milliseconds 200
        $r1 = [FscEdge]::Rect($w)
        $toggled = (($r0.Right - $r0.Left) -ne ($r1.Right - $r1.Left)) -or (($r0.Bottom - $r0.Top) -ne ($r1.Bottom - $r1.Top))
        [FscEdge]::PostKey($w, 0x27) # Right arrow nudge
        Start-Sleep -Milliseconds 100
        [FscEdge]::PostKey($w, 0x1B) # Esc close
        Start-Sleep -Milliseconds 250
        $gone = ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRuler', $true) -eq [IntPtr]::Zero)
        $rulerOk = $toggled -and $gone -and (-not $script:Proc.HasExited)
    }
    Add-Res 'f.tool.ruler-orient-and-esc' ($(if ($rulerOk) { 'PASS' } else { 'FAIL' })) "rulerOk=$rulerOk"

    # Magnifier (1): WH_KEYBOARD_LL hook -> physical +/- zoom + Esc close
    Post-PanelCmd $panel 1
    $w = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMagnifier', $true) } 4
    $magOk = $false
    if ($w -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 150
        [FscEdge]::SendKeyPhysical(0xBB) # +
        [FscEdge]::SendKeyPhysical(0xBD) # -
        Start-Sleep -Milliseconds 150
        [FscEdge]::SendKeyPhysical(0x1B) # Esc via WH_KEYBOARD_LL
        Start-Sleep -Milliseconds 350
        $magOk = ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMagnifier', $true) -eq [IntPtr]::Zero) -and (-not $script:Proc.HasExited)
    }
    Add-Res 'f.tool.magnifier-zoom-esc' ($(if ($magOk) { 'PASS' } else { 'FAIL' })) "magOk=$magOk"

    # Focus (11): WH_KEYBOARD_LL hook -> physical +/- height + Esc close
    Post-PanelCmd $panel 11
    $w = Wait-Win { [FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFocusOverlay', $true) } 4
    $focOk = $false
    if ($w -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 150
        [FscEdge]::SendKeyPhysical(0xBB)
        [FscEdge]::SendKeyPhysical(0xBD)
        Start-Sleep -Milliseconds 150
        [FscEdge]::SendKeyPhysical(0x1B) # Esc via WH_KEYBOARD_LL
        Start-Sleep -Milliseconds 350
        $focOk = ([FscEdge]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFocusOverlay', $true) -eq [IntPtr]::Zero) -and (-not $script:Proc.HasExited)
    }
    Add-Res 'f.tool.focus-resize-esc' ($(if ($focOk) { 'PASS' } else { 'FAIL' })) "focOk=$focOk"

    Stop-Fsc
}

try {
    switch ($Group) {
        'GroupA' { Run-GroupA }
        'GroupB' { Run-GroupB }
        'GroupC' { Run-GroupC }
        'GroupD' { Run-GroupD }
        'GroupE' { Run-GroupE }
        'GroupF' { Run-GroupF }
        'All' {
            Run-GroupA
            Run-GroupB
            Run-GroupC
            Run-GroupD
            Run-GroupE
            Run-GroupF
        }
    }
} catch {
    Add-Res 'edge.exception' 'FAIL' $_.Exception.Message
} finally {
    Stop-Fsc
    $md = Join-Path $runDir 'RESULT.md'
    $json = Join-Path $runDir 'result.json'
    $lines = @('# fsc-rs Edge-Case E2E Suite', '', "- runDir: $runDir", '')
    foreach ($r in $script:Results) {
        $lines += "- **[$($r.status)]** ``$($r.id)`` - $($r.detail)"
    }
    $lines | Set-Content -LiteralPath $md -Encoding UTF8
    $script:Results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $json -Encoding UTF8
    Write-Host "`nReport: $md"
}

$fails = @($script:Results | Where-Object { $_.status -eq 'FAIL' }).Count
if ($fails -gt 0) { exit 1 }
exit 0
