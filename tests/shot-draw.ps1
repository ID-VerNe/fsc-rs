param([string]$Tool = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'tests\out'

Add-Type -TypeDefinition @'
using System;using System.Text;using System.Runtime.InteropServices;
public class E{
[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,uint d,uint x,uint y,IntPtr e);
[DllImport("user32.dll")]public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
public static void Dpi(){SetProcessDpiAwarenessContext(new IntPtr(-4));}
[DllImport("user32.dll")]public static extern void keybd_event(byte v,byte s,uint f,IntPtr e);
[DllImport("user32.dll")]public static extern bool EnumWindows(EnumWindowsProc cb,IntPtr l);
public delegate bool EnumWindowsProc(IntPtr h,IntPtr l);
[DllImport("user32.dll")]public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
[DllImport("user32.dll")]public static extern int GetClassNameA(IntPtr h,IntPtr b,int n);
[DllImport("user32.dll")]public static extern int GetWindowTextA(IntPtr h,StringBuilder s,int n);
[DllImport("user32.dll")]public static extern int GetSystemMetrics(int i);
[DllImport("user32.dll")]public static extern bool PostMessageA(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll")]public static extern bool GetWindowRect(IntPtr h,out RECT r);
public struct RECT{public int left,top,right,bottom;}
public static string Cls(IntPtr h){var b=Marshal.AllocHGlobal(256);GetClassNameA(h,b,256);return Marshal.PtrToStringAnsi(b);}
public static IntPtr Find(uint pid,string title){
  IntPtr f=IntPtr.Zero;
  EnumWindows(delegate(IntPtr h,IntPtr l){uint p;GetWindowThreadProcessId(h,out p);
    if(p!=pid)return true; var sb=new StringBuilder(512);GetWindowTextA(h,sb,512);
    if(sb.ToString()==title){f=h;return false;} return true;},IntPtr.Zero);
  return f;}
public static void Key(IntPtr h,uint vk,uint scan){
  // Our handler reads only wParam; lParam is irrelevant, so keep it simple
  // (a 0x80000000 literal does not fit in C# int and broke the compile).
  PostMessageA(h,0x0100,(IntPtr)vk,(IntPtr)scan);
  PostMessageA(h,0x0101,(IntPtr)vk,(IntPtr)scan);}
[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]public static extern bool AttachThreadInput(uint a,uint b,uint f);
[DllImport("kernel32.dll")]public static extern uint GetCurrentThreadId();
[DllImport("user32.dll")]public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")]public static extern bool BringWindowToTop(IntPtr h);
[DllImport("user32.dll")]public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int cx,int cy,uint flags);
[DllImport("user32.dll")]public static extern bool ShowWindow(IntPtr h,int cmd);
/// Raise `h` above whatever covers it. A bare SetForegroundWindow is refused
/// when the caller is not in the foreground; attaching to the current
/// foreground thread's input queue lifts that restriction (same trick the
/// product itself uses in preview.rs).
public static void Fore(IntPtr h){
  if(h==IntPtr.Zero)return;
  uint pid;
  uint fg=GetWindowThreadProcessId(GetForegroundWindow(),out pid);
  uint me=GetCurrentThreadId();
  AttachThreadInput(me,fg,1);
  SetForegroundWindow(h);BringWindowToTop(h);
  AttachThreadInput(me,fg,0);}
}
'@

[E]::Dpi()
Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
$env:FSC_RS_OUT = Join-Path $out 'saved.png'
$p = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') -WorkingDirectory $root -PassThru `
    -RedirectStandardError (Join-Path $out 'e.txt') -RedirectStandardOutput (Join-Path $out 'o.txt')
Start-Sleep -Milliseconds 1500

# 1920x1080 centred on the virtual screen, clamped to it: a small region can
# land entirely inside a black console window and fake a black capture.
$vx=[E]::GetSystemMetrics(76);$vy=[E]::GetSystemMetrics(77)
$vw=[E]::GetSystemMetrics(78);$vh=[E]::GetSystemMetrics(79)
$cx=$vx+$vw/2;$cy=$vy+$vh/2
$x0=[int][Math]::Max($vx,$cx-960);$y0=[int][Math]::Max($vy,$cy-540)
$x1=[int][Math]::Min($vx+$vw-1,$cx+960);$y1=[int][Math]::Min($vy+$vh-1,$cy+540)
[void][E]::SetCursorPos($x0,$y0); Start-Sleep -Milliseconds 200
[E]::keybd_event(0x12,0x38,0,[IntPtr]::Zero);[E]::keybd_event(0x41,0x1E,0,[IntPtr]::Zero)
[E]::keybd_event(0x41,0x1E,2,[IntPtr]::Zero);[E]::keybd_event(0x12,0x38,2,[IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[E]::mouse_event(2,0,0,0,[IntPtr]::Zero);[void][E]::SetCursorPos($x1,$y1);Start-Sleep -Milliseconds 250
[E]::mouse_event(4,0,0,0,[IntPtr]::Zero);Start-Sleep -Milliseconds 1200

$prev = [E]::Find($p.Id,'FastStone Editor')
$draw = [E]::Find($p.Id,'Draw')
[E]::Key($prev, 0x44, 0x20)
Start-Sleep -Milliseconds 1500

# Optional tool switch for option-page screenshots: pass e.g. -Tool F9.
$vk = switch ($Tool) {
    'F9' { 0x78 } 'F10' { 0x79 } 'F11' { 0x7A } 'F12' { 0x7B } 'F4' { 0x73 } default { 0 }
}
if ($vk -ne 0) {
    [E]::Key($draw, $vk, 0)
    Start-Sleep -Milliseconds 700
}

# Raise the draw window above the terminal before shooting: a screenshot of a
# covered region is a screenshot of the console, not of the app (that is what
# made earlier reviews see "black boxes" that were never there).
[E]::Fore($draw)
# The preview window overlaps the Draw frame at 1440p; hide it for a clean shot.
[E]::ShowWindow($prev, 0) | Out-Null
# The preview is also top-level; HWND_TOPMOST guarantees the Draw window is
# not covered when the desktop shot is taken (SWP_NOSIZE|SWP_NOMOVE|SWP_NOACTIVATE).
[E]::SetWindowPos($draw, [IntPtr](-1), 0, 0, 0, 0, 0x0013) | Out-Null
Start-Sleep -Milliseconds 400

$r = New-Object E+RECT
[void][E]::GetWindowRect($draw,[ref]$r)
Write-Host ("draw rect = {0},{1} {2},{3}" -f $r.left,$r.top,$r.right,$r.bottom)
& (Join-Path $root 'target\debug\examples\shot.exe') (Join-Path $out 'full.png')
Start-Sleep -Milliseconds 300
Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
Write-Host "done"
