# fsc-rs Full Batched Real-Machine E2E Verification Suite (Batches 2-5)
# Strictly serial foreground execution on one desktop per AGENTS.md.
# Uses isolated copy of fsc.db so user config is never mutated.

[CmdletBinding()]
param(
    [string]$Exe = '',
    [string]$ShotDir = '',
    [ValidateSet('All', 'Batch2', 'Batch3', 'Batch4', 'Batch5')]
    [string]$Batch = 'All',
    [int]$IdleSeconds = 15
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Exe) { $Exe = Join-Path $root 'target\release\fsc-rs.exe' }
$outRoot = Join-Path $PSScriptRoot 'out\full-suite'
$runDir = Join-Path $outRoot (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force -Path $runDir | Out-Null
if (-not $ShotDir) { $ShotDir = Join-Path $runDir 'shots' }
New-Item -ItemType Directory -Force -Path $ShotDir | Out-Null

Add-Type -AssemblyName System.Drawing

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public class FscSuite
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
    public static void PostCmd(IntPtr h, int cmd) {
        PostMessage(h, 0x0111, (IntPtr)cmd, IntPtr.Zero); // WM_COMMAND
    }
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
    public static void DragPhysical(int x0, int y0, int x1, int y1, int steps) {
        SetCursorPos(x0, y0);
        System.Threading.Thread.Sleep(80);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        for (int i = 1; i <= steps; i++) {
            SetCursorPos(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps);
            System.Threading.Thread.Sleep(20);
        }
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public static void ClickPhysical(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(50);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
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

[FscSuite]::Dpi() | Out-Null

$script:Proc = $null
$script:LogOut = ''
$script:LogErr = ''
$script:Results = New-Object System.Collections.Generic.List[object]

function Add-Res($id, $status, $detail, $ev = '') {
    $script:Results.Add([pscustomobject]@{ id = $id; status = $status; detail = $detail; evidence = $ev })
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
    $fg = [FscSuite]::GetForegroundWindow()
    $fgThread = 0
    [FscSuite]::GetWindowThreadProcessId($fg, [ref]$fgThread) | Out-Null
    $myThread = [FscSuite]::GetCurrentThreadId()
    [FscSuite]::AttachThreadInput($myThread, $fgThread, $true) | Out-Null
    [FscSuite]::SetForegroundWindow($hwnd) | Out-Null
    $ok = $false
    $dl = (Get-Date).AddMilliseconds(900)
    while ((Get-Date) -lt $dl) {
        Start-Sleep -Milliseconds 60
        if ([FscSuite]::GetForegroundWindow() -eq $hwnd) { $ok = $true; break }
    }
    [FscSuite]::AttachThreadInput($myThread, $fgThread, $false) | Out-Null
    return $ok
}

function Save-Shot([IntPtr]$hwnd, [string]$name) {
    if ($hwnd -eq [IntPtr]::Zero) { return '' }
    $r = [FscSuite]::Rect($hwnd)
    $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
    if ($w -le 0 -or $h -le 0) { return '' }
    $p = Join-Path $ShotDir $name
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size)
        $bmp.Save($p, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally { $g.Dispose(); $bmp.Dispose() }
    return $p
}

function Stop-Fsc {
    if ($script:Proc -and -not $script:Proc.HasExited) {
        Stop-Process -Id $script:Proc.Id -Force -ErrorAction SilentlyContinue
    }
    Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    $script:Proc = $null
    Start-Sleep -Milliseconds 300
}

function Start-Fsc([string]$dbPath, [string]$tag, [bool]$trace = $true, [string]$outPng = '') {
    Stop-Fsc
    if ($trace) { $env:FSC_RS_TRACE = '1' } else { Remove-Item Env:FSC_RS_TRACE -ErrorAction SilentlyContinue }
    if ($outPng) { $env:FSC_RS_OUT = $outPng } else { Remove-Item Env:FSC_RS_OUT -ErrorAction SilentlyContinue }
    $script:LogOut = Join-Path $runDir "$tag.out.log"
    $script:LogErr = Join-Path $runDir "$tag.err.log"
    $script:Proc = Start-Process -FilePath $Exe -ArgumentList @($dbPath) -WorkingDirectory $root -PassThru `
        -RedirectStandardOutput $script:LogOut -RedirectStandardError $script:LogErr
    $panel = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureMainPanel', $true) } 8
    if ($panel -eq [IntPtr]::Zero) { throw "main panel did not appear ($tag)" }
    [FscSuite]::SetWindowPos($panel, [IntPtr]::Zero, 100, 100, 0, 0, 0x0041) | Out-Null
    Start-Sleep -Milliseconds 250
    return $panel
}

function Close-AnyPreview {
    $prev = [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true)
    if ($prev -ne [IntPtr]::Zero) {
        [FscSuite]::PostKey($prev, 0x1B)
        $dl = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $dl -and [FscSuite]::IsWindowVisible($prev)) { Start-Sleep -Milliseconds 80 }
    }
    # Dismiss any unexpected modal MessageBox (#32770)
    $dlg = [FscSuite]::FindByClass([uint32]$script:Proc.Id, '#32770', $true)
    if ($dlg -ne [IntPtr]::Zero) {
        [FscSuite]::PostKey($dlg, 0x1B)
        Start-Sleep -Milliseconds 250
    }
}

function Post-PanelCmd([IntPtr]$panel, [int]$cmd) {
    [FscSuite]::PostMessage($panel, 0x8002, [IntPtr]$cmd, [IntPtr]::Zero) | Out-Null
}

function Configure-ViaSettings([IntPtr]$panel, [hashtable]$opts) {
    # Open Settings dialog (CMD_SETTINGS = 23)
    Post-PanelCmd $panel 23
    $dlg = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureSettingsDialog', $true) } 5
    if ($dlg -eq [IntPtr]::Zero) { throw 'Settings dialog did not appear' }
    Start-Sleep -Milliseconds 150

    $edits = [FscSuite]::ChildrenByClass($dlg, 'Edit')
    $combos = [FscSuite]::ChildrenByClass($dlg, 'ComboBox')

    if ($opts.ContainsKey('Delay') -and $edits.Count -ge 1) {
        [FscSuite]::SendMessageW($edits[0], 0x000C, [IntPtr]::Zero, [string]$opts['Delay']) | Out-Null
    }
    if ($opts.ContainsKey('AutoSaveDir') -and $edits.Count -ge 2) {
        [FscSuite]::SendMessageW($edits[1], 0x000C, [IntPtr]::Zero, [string]$opts['AutoSaveDir']) | Out-Null
    }
    if ($opts.ContainsKey('DestIndex') -and $combos.Count -ge 1) {
        # CB_SETCURSEL = 0x014E
        [FscSuite]::SendMessage($combos[0], 0x014E, [IntPtr]$opts['DestIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('LangIndex') -and $combos.Count -ge 3) {
        [FscSuite]::SendMessage($combos[2], 0x014E, [IntPtr]$opts['LangIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('IconIndex') -and $combos.Count -ge 4) {
        [FscSuite]::SendMessage($combos[3], 0x014E, [IntPtr]$opts['IconIndex'], [IntPtr]::Zero) | Out-Null
    }
    if ($opts.ContainsKey('Shot')) {
        if ($opts.ContainsKey('TabCmd')) {
            [FscSuite]::PostCmd($dlg, $opts['TabCmd'])
            Start-Sleep -Milliseconds 150
        }
        $null = Save-Shot $dlg $opts['Shot']
    }
    if ($opts['Cancel']) {
        [FscSuite]::PostCmd($dlg, 1011) # ID_CANCEL
    } else {
        [FscSuite]::PostCmd($dlg, 1010) # ID_OK
    }
    $dl = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $dl -and [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureSettingsDialog', $true) -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 80
    }
    Start-Sleep -Milliseconds 250
}

function Make-IsolatedDb([string]$name) {
    $src = 'C:\Users\VerNe\Desktop\FSCapture\fsc.db'
    $dst = Join-Path $runDir "$name.db"
    Copy-Item -LiteralPath $src -Destination $dst -Force
    return $dst
}

# ===========================================================================
# BATCH 2: Capture Modes, Hotkeys & Output Routing
# ===========================================================================
function Run-Batch2 {
    Write-Host "`n================ BATCH 2: Capture Modes, Hotkeys & Output Routing ================"
    $db = Make-IsolatedDb 'batch2'
    $panel = Start-Fsc $db 'batch2' $true

    # Set Destination = Editor (0), Delay = 0 so captures open Preview cleanly first
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }
    Add-Res 'b2.setup.editor-dest' 'PASS' 'Set Destination=Editor, Delay=0 via Settings dialog'

    # 2.1 Full Screen (CMD_FULL_SCREEN = 5)
    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    Add-Res 'b2.capture.fullscreen' ($(if ($prev -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "preview=$prev"
    Close-AnyPreview

    # 2.2 Active Window (CMD_ACTIVE_WINDOW = 20) with Notepad in foreground
    $np = Start-Process notepad.exe -WindowStyle Normal -PassThru
    Start-Sleep -Milliseconds 1000
    $npWin = Wait-Win { [FscSuite]::FindByClass([uint32]$np.Id, 'Notepad', $true) } 4
    if ($npWin -ne [IntPtr]::Zero) { $null = Ensure-Fg $npWin; Start-Sleep -Milliseconds 200 }
    Post-PanelCmd $panel 20
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    $shot = if ($prev -ne [IntPtr]::Zero) { Save-Shot $prev 'batch2-active-window.png' } else { '' }
    Add-Res 'b2.capture.active-window' ($(if ($prev -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "preview=$prev" $shot
    Close-AnyPreview

    # 2.3 Window/Object overlay (CMD_WINDOW_OBJECT = 2) -> verify overlay + Esc
    Post-PanelCmd $panel 2
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureWindowOverlay', $true) } 5
    Add-Res 'b2.capture.window-overlay' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    # 2.4 Rectangle overlay (CMD_RECTANGLE = 3) -> verify overlay + Esc
    Post-PanelCmd $panel 3
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 5
    Add-Res 'b2.capture.rect-overlay' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    # 2.5 Freehand overlay (CMD_FREEHAND = 4) -> verify overlay + Esc
    Post-PanelCmd $panel 4
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFreehandOverlay', $true) } 5
    Add-Res 'b2.capture.freehand-overlay' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    # 2.6 Fixed Region overlay (CMD_FIXED_REGION = 7) -> click to accept -> preview opens
    Post-PanelCmd $panel 7
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureFixedRegionOverlay', $true) } 5
    $fixedOk = $false
    if ($ov -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 200
        [FscSuite]::PostMouseUp($ov, 400, 300)
        $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
        $fixedOk = ($prev -ne [IntPtr]::Zero)
        if (-not $fixedOk) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 200 }
    }
    Add-Res 'b2.capture.fixed-region' ($(if ($fixedOk) { 'PASS' } else { 'FAIL' })) "overlay=$ov accepted=$fixedOk"
    Close-AnyPreview

    # 2.7 Scrolling Window overlay (CMD_SCROLLING = 6) -> verify overlay + Esc
    Post-PanelCmd $panel 6
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureScrollOverlay', $true) } 5
    Add-Res 'b2.capture.scroll-overlay' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    # 2.8 Physical Hotkeys: Alt+Shift+A (Window), Alt+A (Rect), Ctrl+Alt+Shift+A (Scroll)
    [FscSuite]::SendCombo([byte[]]@(0x12, 0x10), 0x41) # Alt+Shift+A
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureWindowOverlay', $true) } 3
    Add-Res 'b2.hotkey.alt-shift-a' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    [FscSuite]::SendCombo([byte[]]@(0x12), 0x41) # Alt+A
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureRectOverlay', $true) } 3
    Add-Res 'b2.hotkey.alt-a' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    [FscSuite]::SendCombo([byte[]]@(0x11, 0x12, 0x10), 0x41) # Ctrl+Alt+Shift+A
    $ov = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FSCaptureScrollOverlay', $true) } 3
    Add-Res 'b2.hotkey.ctrl-alt-shift-a' ($(if ($ov -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "overlay=$ov"
    if ($ov -ne [IntPtr]::Zero) { [FscSuite]::PostKey($ov, 0x1B); Start-Sleep -Milliseconds 300 }

    # 2.9 Repeat Last (CMD_REPEAT = 15): first run Full Screen so last mode is non-interactive
    Post-PanelCmd $panel 5
    $prev0 = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
    Close-AnyPreview
    Post-PanelCmd $panel 15
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 6
    Add-Res 'b2.capture.repeat-last' ($(if ($prev -ne [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "preview=$prev"
    Close-AnyPreview

    # 2.10 Output Routing: To Draw (index 5 -> CaptureDest::Draw)
    Configure-ViaSettings $panel @{ DestIndex = 5 }
    Post-PanelCmd $panel 5
    $draw = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'Window Class', $true) } 8
    $panelHiddenDuringDraw = -not [FscSuite]::IsWindowVisible($panel)
    Add-Res 'b2.output.to-draw' ($(if ($draw -ne [IntPtr]::Zero -and $panelHiddenDuringDraw) { 'PASS' } else { 'FAIL' })) "draw=$draw panelHiddenDuringDraw=$panelHiddenDuringDraw"
    if ($draw -ne [IntPtr]::Zero) { [FscSuite]::PostKey($draw, 0x1B); Start-Sleep -Milliseconds 600 }
    Close-AnyPreview

    # 2.11 Output Routing: To Auto Save (index 3 -> CaptureDest::AutoSave)
    $autoDir = Join-Path $runDir 'autosave'
    New-Item -ItemType Directory -Force -Path $autoDir | Out-Null
    Configure-ViaSettings $panel @{ DestIndex = 3; AutoSaveDir = $autoDir }
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 1800
    $autoFiles = @(Get-ChildItem -LiteralPath $autoDir -File -ErrorAction SilentlyContinue)
    Add-Res 'b2.output.autosave' ($(if ($autoFiles.Count -ge 1) { 'PASS' } else { 'FAIL' })) ("files=" + $autoFiles.Count + $(if ($autoFiles.Count -ge 1) { " ($($autoFiles[0].Name), $($autoFiles[0].Length)B)" } else { '' }))
    Close-AnyPreview

    # 2.12 Output Routing: To Clipboard (index 1 -> CaptureDest::Clipboard)
    [FscSuite]::ClearClipboard() | Out-Null
    Configure-ViaSettings $panel @{ DestIndex = 1 }
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 1800
    $clipErrDlg = [FscSuite]::FindByClass([uint32]$script:Proc.Id, '#32770', $true)
    $hasClip = [FscSuite]::HasClipboardImage()
    Add-Res 'b2.output.clipboard' ($(if ($hasClip -and $clipErrDlg -eq [IntPtr]::Zero) { 'PASS' } else { 'FAIL' })) "hasClipboardImage=$hasClip errDlg=$clipErrDlg"
    Close-AnyPreview

    # 2.13 Delay countdown (Delay = 2s, Destination = Editor)
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '2' }
    $t0 = Get-Date
    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    $elapsed = ((Get-Date) - $t0).TotalSeconds
    Add-Res 'b2.option.delay-2s' ($(if ($prev -ne [IntPtr]::Zero -and $elapsed -ge 1.8) { 'PASS' } else { 'FAIL' })) ("elapsed={0:N2}s preview={1}" -f $elapsed, $prev)
    Close-AnyPreview

    Stop-Process -Id $np.Id -Force -ErrorAction SilentlyContinue
    Stop-Fsc
}

# ===========================================================================
# BATCH 3: Preview / Editor Operations
# ===========================================================================
function Run-Batch3 {
    Write-Host "`n================ BATCH 3: Preview / Editor Operations ================"
    $db = Make-IsolatedDb 'batch3'
    $panel = Start-Fsc $db 'batch3' $true
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    # Open 1st capture
    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    if ($prev -eq [IntPtr]::Zero) { Add-Res 'b3.preview.open' 'FAIL' 'preview did not appear'; Stop-Fsc; return }
    $shot1 = Save-Shot $prev 'batch3-preview-initial.png'
    Add-Res 'b3.preview.open' 'PASS' ("title='" + [FscSuite]::Title($prev) + "'") $shot1

    # Zoom: Actual Size (1060), Zoom In (1063), Zoom Out (1064), Fit Window (1061)
    [FscSuite]::PostCmd($prev, 1060); Start-Sleep -Milliseconds 150
    [FscSuite]::PostCmd($prev, 1063); Start-Sleep -Milliseconds 150
    [FscSuite]::PostCmd($prev, 1064); Start-Sleep -Milliseconds 150
    [FscSuite]::PostCmd($prev, 1061); Start-Sleep -Milliseconds 200
    Add-Res 'b3.preview.zoom' ($(if (-not $script:Proc.HasExited -and [FscSuite]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) '1:1/In/Out/Fit executed without crash'

    # Selection + Crop (1016) + Undo (1010) + Redo (1011)
    $cr = [FscSuite]::ClientRect($prev)
    $x0 = [int]($cr.Right * 0.25); $y0 = 130
    $x1 = [int]($cr.Right * 0.65); $y1 = [int]($cr.Bottom - 80)
    [FscSuite]::PostMouseDown($prev, $x0, $y0)
    for ($i = 1; $i -le 6; $i++) {
        [FscSuite]::PostMouseMove($prev, $x0 + [int](($x1 - $x0)*$i/6), $y0 + [int](($y1 - $y0)*$i/6), $true)
        Start-Sleep -Milliseconds 20
    }
    [FscSuite]::PostMouseUp($prev, $x1, $y1)
    Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1016) # Crop
    Start-Sleep -Milliseconds 300
    $titleAfterCrop = [FscSuite]::Title($prev)
    [FscSuite]::PostCmd($prev, 1010) # Undo
    Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1011) # Redo
    Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1010) # Undo back to full
    Start-Sleep -Milliseconds 250
    Add-Res 'b3.preview.crop-undo-redo' ($(if (-not $script:Proc.HasExited -and [FscSuite]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) "titleAfterCrop='$titleAfterCrop'"

    # Rotate CW (1020), Flip H (1023), Resize 50% (1025)
    [FscSuite]::PostCmd($prev, 1020); Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1023); Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1025); Start-Sleep -Milliseconds 350
    Add-Res 'b3.preview.transforms' ($(if (-not $script:Proc.HasExited -and [FscSuite]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) 'RotateCW/FlipH/Resize50 executed'

    # Effects: Grayscale (1040), Border (1052), DropShadow (1053), Caption (1054)
    [FscSuite]::PostCmd($prev, 1040); Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1052); Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1053); Start-Sleep -Milliseconds 250
    [FscSuite]::PostCmd($prev, 1054); Start-Sleep -Milliseconds 350
    $shotFx = Save-Shot $prev 'batch3-preview-effects.png'
    Add-Res 'b3.preview.effects' ($(if (-not $script:Proc.HasExited -and [FscSuite]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) 'Grayscale/Border/DropShadow/Caption executed' $shotFx

    # Save-As dialog (CMD_SAVE_AS = 1002) -> Esc cancel
    [FscSuite]::PostCmd($prev, 1002)
    $dlg = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, '#32770', $true) } 4
    $saveDlgOk = ($dlg -ne [IntPtr]::Zero)
    if ($saveDlgOk) { [FscSuite]::PostKey($dlg, 0x1B); Start-Sleep -Milliseconds 300 }
    Add-Res 'b3.preview.save-as-dialog' ($(if ($saveDlgOk -and [FscSuite]::IsWindowVisible($prev)) { 'PASS' } else { 'FAIL' })) "dlg=$dlg"

    # 2nd capture while preview is open (post CMD_FULL_SCREEN to panel) -> verify tab 2 actually added
    Post-PanelCmd $panel 5
    Start-Sleep -Milliseconds 1400
    $alive2 = (-not $script:Proc.HasExited) -and [FscSuite]::IsWindowVisible($prev)
    $outText = if (Test-Path -LiteralPath $script:LogOut) { Get-Content -LiteralPath $script:LogOut -Raw } else { '' }
    $tabAdded = $outText -match 'added capture as a new editor tab'
    # Close Tab 2 -> Preview must stay open (Tab 1 remains)
    [FscSuite]::PostCmd($prev, 1071) # CMD_CLOSE_TAB
    Start-Sleep -Milliseconds 300
    $stillOpenAfterCloseTab2 = [FscSuite]::IsWindowVisible($prev)
    $shotTab2 = Save-Shot $prev 'batch3-preview-tab2.png'
    Add-Res 'b3.preview.second-capture-tab' ($(if ($alive2 -and $tabAdded -and $stillOpenAfterCloseTab2) { 'PASS' } else { 'FAIL' })) "alive=$alive2 tabAdded=$tabAdded stillOpenAfterCloseTab2=$stillOpenAfterCloseTab2" $shotTab2

    Stop-Fsc
}

# ===========================================================================
# BATCH 4: Draw Tools, Coords, Handles, Keymap, OK/Cancel
# ===========================================================================
function Run-Batch4 {
    Write-Host "`n================ BATCH 4: Draw Tools, Coords, Handles & RoundTrip ================"
    $db = Make-IsolatedDb 'batch4'
    $savedPng = Join-Path $runDir 'batch4-draw-saved.png'
    $panel = Start-Fsc $db 'batch4' $true $savedPng
    Configure-ViaSettings $panel @{ DestIndex = 0; Delay = '0' }

    Post-PanelCmd $panel 5
    $prev = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'FscRsPreview', $true) } 8
    if ($prev -eq [IntPtr]::Zero) { Add-Res 'b4.draw.open' 'FAIL' 'preview did not appear'; Stop-Fsc; return }

    [FscSuite]::PostKey($prev, 0x44) # D -> Draw
    $draw = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'Window Class', $true) } 8
    if ($draw -eq [IntPtr]::Zero) { Add-Res 'b4.draw.open' 'FAIL' 'Draw did not appear'; Stop-Fsc; return }
    Start-Sleep -Milliseconds 500
    $shotInit = Save-Shot $draw 'batch4-draw-initial.png'
    Add-Res 'b4.draw.open' 'PASS' "draw=$draw" $shotInit

    $null = Ensure-Fg $draw
    $r = [FscSuite]::Rect($draw)

    # Rectangle (F9 = 0x78)
    [FscSuite]::PostKey($draw, 0x78); Start-Sleep -Milliseconds 200
    [FscSuite]::DragPhysical($r.Left + 160, $r.Top + 140, $r.Left + 360, $r.Top + 260, 8)
    Start-Sleep -Milliseconds 250

    # Step Number (F5 = 0x74)
    [FscSuite]::PostKey($draw, 0x74); Start-Sleep -Milliseconds 200
    [FscSuite]::ClickPhysical($r.Left + 420, $r.Top + 160); Start-Sleep -Milliseconds 150
    [FscSuite]::ClickPhysical($r.Left + 470, $r.Top + 160); Start-Sleep -Milliseconds 150
    [FscSuite]::ClickPhysical($r.Left + 520, $r.Top + 160); Start-Sleep -Milliseconds 200

    # Highlighter (F12 = 0x7B)
    [FscSuite]::PostKey($draw, 0x7B); Start-Sleep -Milliseconds 200
    [FscSuite]::DragPhysical($r.Left + 160, $r.Top + 300, $r.Left + 440, $r.Top + 330, 8)
    Start-Sleep -Milliseconds 250

    # Select (F1 = 0x70) -> click rect border & nudge with Arrow keys + Ctrl+Arrow
    [FscSuite]::PostKey($draw, 0x70); Start-Sleep -Milliseconds 200
    [FscSuite]::ClickPhysical($r.Left + 160, $r.Top + 180); Start-Sleep -Milliseconds 200
    [FscSuite]::SendKeyPhysical(0x27) # Right
    [FscSuite]::SendCtrlKey(0x27)     # Ctrl+Right
    Start-Sleep -Milliseconds 200

    # Maximize Draw window (#10) and draw another rect
    [FscSuite]::ShowWindow($draw, 3) | Out-Null # SW_MAXIMIZE
    Start-Sleep -Milliseconds 350
    $rm = [FscSuite]::Rect($draw)
    [FscSuite]::PostKey($draw, 0x78); Start-Sleep -Milliseconds 200
    [FscSuite]::DragPhysical($rm.Left + 300, $rm.Top + 220, $rm.Left + 520, $rm.Top + 360, 8)
    Start-Sleep -Milliseconds 300
    $shotAnn = Save-Shot $draw 'batch4-draw-annotated-max.png'
    Add-Res 'b4.draw.tools-and-max' ($(if (-not $script:Proc.HasExited -and [FscSuite]::IsWindowVisible($draw)) { 'PASS' } else { 'FAIL' })) 'Rect+Number+Highlight+Select+Maximize OK' $shotAnn

    # Restore & Cancel (Esc) -> Draw hides, Preview restored
    [FscSuite]::ShowWindow($draw, 9) | Out-Null # SW_RESTORE
    Start-Sleep -Milliseconds 200
    [FscSuite]::PostKey($draw, 0x1B)
    Start-Sleep -Milliseconds 600
    $cancelOk = (-not $script:Proc.HasExited) -and (-not [FscSuite]::IsWindowVisible($draw)) -and [FscSuite]::IsWindowVisible($prev)
    Add-Res 'b4.draw.cancel-esc' ($(if ($cancelOk) { 'PASS' } else { 'FAIL' })) "drawVis=$([FscSuite]::IsWindowVisible($draw)) prevVis=$([FscSuite]::IsWindowVisible($prev))"

    # Re-open D -> draw rect -> Ctrl+S -> verify saved PNG & preview restored
    [FscSuite]::PostKey($prev, 0x44)
    $draw2 = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, 'Window Class', $true) } 6
    if ($draw2 -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 300
        $null = Ensure-Fg $draw2
        $r2 = [FscSuite]::Rect($draw2)
        [FscSuite]::PostKey($draw2, 0x78); Start-Sleep -Milliseconds 200
        [FscSuite]::DragPhysical($r2.Left + 180, $r2.Top + 160, $r2.Left + 380, $r2.Top + 280, 8)
        Start-Sleep -Milliseconds 300
        $null = Ensure-Fg $draw2
        [FscSuite]::SendCtrlKey(0x53) # Ctrl+S
        Start-Sleep -Seconds 2
    }
    $savedOk = (Test-Path -LiteralPath $savedPng) -and ((Get-Item -LiteralPath $savedPng).Length -gt 1000)
    $restoredOk = (-not $script:Proc.HasExited) -and [FscSuite]::IsWindowVisible($prev) -and (-not [FscSuite]::IsWindowVisible($draw2))
    Add-Res 'b4.draw.save-flatten' ($(if ($savedOk -and $restoredOk) { 'PASS' } else { 'FAIL' })) "savedOk=$savedOk restoredOk=$restoredOk"

    Stop-Fsc
}

# ===========================================================================
# BATCH 5: Settings, i18n, Icon Size, Screen Tools, Idle, Clean Exit
# ===========================================================================
function Run-Batch5 {
    Write-Host "`n================ BATCH 5: Settings, i18n, IconSize, Screen Tools & Idle ================"
    $db = Make-IsolatedDb 'batch5'
    $panel = Start-Fsc $db 'batch5' $true

    $rBefore = [FscSuite]::Rect($panel)
    $wBefore = $rBefore.Right - $rBefore.Left

    # 5.1 Settings Dialog Open + Screenshot + Cancel
    Configure-ViaSettings $panel @{ Cancel = $true; Shot = 'batch5-settings-dialog.png'; TabCmd = 1001 }
    Add-Res 'b5.settings.open-cancel' ($(if (-not $script:Proc.HasExited) { 'PASS' } else { 'FAIL' })) 'Settings dialog opened and cancelled' (Join-Path $ShotDir 'batch5-settings-dialog.png')

    # 5.2 Switch Language=English (1) + IconSize=Large (2) -> verify panel width grew
    Configure-ViaSettings $panel @{ LangIndex = 1; IconIndex = 2; TabCmd = 1003; Shot = 'batch5-settings-general.png' }
    $rAfter = [FscSuite]::Rect($panel)
    $wAfter = $rAfter.Right - $rAfter.Left
    $shotPanelLarge = Save-Shot $panel 'batch5-panel-en-large.png'
    Add-Res 'b5.ui.icon-size-and-lang' ($(if ($wAfter -gt $wBefore) { 'PASS' } else { 'FAIL' })) "panelWidth $wBefore -> $wAfter" $shotPanelLarge

    # Switch back to ZhCn (2) + Small (0)
    Configure-ViaSettings $panel @{ LangIndex = 2; IconIndex = 0 }
    $rRestored = [FscSuite]::Rect($panel)
    $wRestored = $rRestored.Right - $rRestored.Left
    Add-Res 'b5.ui.restore-zh-small' ($(if ($wRestored -lt $wAfter) { 'PASS' } else { 'FAIL' })) "panelWidth $wAfter -> $wRestored"

    # 5.3 Screen Tools: Magnifier (1), Picker (12), Crosshair (13), Ruler (14), Focus (11)
    $tools = @(
        @{ id = 'b5.tool.magnifier'; cmd = 1;  cls = 'FSCaptureMagnifier';     shot = 'batch5-tool-magnifier.png' },
        @{ id = 'b5.tool.picker';    cmd = 12; cls = 'FSCaptureColorPicker';   shot = 'batch5-tool-picker.png' },
        @{ id = 'b5.tool.crosshair'; cmd = 13; cls = 'FSCaptureCrosshair';     shot = '' },
        @{ id = 'b5.tool.ruler';     cmd = 14; cls = 'FSCaptureRuler';         shot = 'batch5-tool-ruler.png' },
        @{ id = 'b5.tool.focus';     cmd = 11; cls = 'FSCaptureFocusOverlay';  shot = '' }
    )
    foreach ($t in $tools) {
        Post-PanelCmd $panel $t.cmd
        $w = Wait-Win { [FscSuite]::FindByClass([uint32]$script:Proc.Id, $t.cls, $true) } 4
        $sh = ''
        if ($w -ne [IntPtr]::Zero) {
            Start-Sleep -Milliseconds 200
            if ($t.shot) { $sh = Save-Shot $w $t.shot }
            # Dismiss via WM_CLOSE (0x0010) + Esc fallback
            [FscSuite]::PostMessage($w, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
            Start-Sleep -Milliseconds 250
            if ([FscSuite]::FindByClass([uint32]$script:Proc.Id, $t.cls, $true) -ne [IntPtr]::Zero) {
                [FscSuite]::PostKey($w, 0x1B)
                Start-Sleep -Milliseconds 250
            }
        }
        $gone = ([FscSuite]::FindByClass([uint32]$script:Proc.Id, $t.cls, $true) -eq [IntPtr]::Zero)
        Add-Res $t.id ($(if ($w -ne [IntPtr]::Zero -and $gone -and -not $script:Proc.HasExited) { 'PASS' } else { 'FAIL' })) "hwnd=$w dismissed=$gone alive=$(-not $script:Proc.HasExited)" $sh
    }

    # 5.4 15s idle stability check
    Write-Host "  Idle check ($IdleSeconds s)..."
    Start-Sleep -Seconds $IdleSeconds
    Add-Res 'b5.idle.stability' ($(if (-not $script:Proc.HasExited) { 'PASS' } else { 'FAIL' })) "alive after ${IdleSeconds}s idle"

    # 5.5 Clean CMD_EXIT (99)
    $null = $script:Proc.Handle
    Post-PanelCmd $panel 99
    $exited = $script:Proc.WaitForExit(4000)
    $code = if ($exited) { $script:Proc.ExitCode } else { -1 }
    Add-Res 'b5.lifecycle.cmd-exit' ($(if ($exited -and ($code -eq 0 -or $null -eq $code)) { 'PASS' } else { 'FAIL' })) "exited=$exited exitCode=$code"

    Stop-Fsc
}

try {
    switch ($Batch) {
        'Batch2' { Run-Batch2 }
        'Batch3' { Run-Batch3 }
        'Batch4' { Run-Batch4 }
        'Batch5' { Run-Batch5 }
        'All' {
            Run-Batch2
            Run-Batch3
            Run-Batch4
            Run-Batch5
        }
    }
} catch {
    Add-Res 'suite.exception' 'FAIL' $_.Exception.Message ''
} finally {
    Stop-Fsc
    $md = Join-Path $runDir 'RESULT.md'
    $json = Join-Path $runDir 'result.json'
    $lines = @('# fsc-rs Full E2E Suite', '', "- runDir: $runDir", "- shotDir: $ShotDir", '')
    foreach ($r in $script:Results) {
        $lines += "- **[$($r.status)]** ``$($r.id)`` - $($r.detail)"
        if ($r.evidence) { $lines += "  - evidence: ``$($r.evidence)``" }
    }
    $lines | Set-Content -LiteralPath $md -Encoding UTF8
    $script:Results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $json -Encoding UTF8
    Write-Host "`nReport: $md"
}

$fails = @($script:Results | Where-Object { $_.status -eq 'FAIL' }).Count
if ($fails -gt 0) { exit 1 }
exit 0
