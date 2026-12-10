$ErrorActionPreference = 'Stop'
$root = 'C:\Users\VerNe\Desktop\fsc-rs'
$out = Join-Path $root 'tests\out'

Add-Type -TypeDefinition @'
using System;using System.Text;using System.Runtime.InteropServices;
public class D{
[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,uint d,uint x,uint y,IntPtr e);
[DllImport("user32.dll")]public static extern void keybd_event(byte v,byte s,uint f,IntPtr e);
[DllImport("user32.dll")]public static extern bool EnumWindows(EnumWindowsProc cb,IntPtr l);
public delegate bool EnumWindowsProc(IntPtr h,IntPtr l);
[DllImport("user32.dll")]public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
[DllImport("user32.dll")]public static extern int GetClassNameA(IntPtr h,IntPtr b,int n);
[DllImport("user32.dll")]public static extern int GetWindowTextA(IntPtr h,StringBuilder s,int n);
[DllImport("user32.dll")]public static extern int GetSystemMetrics(int i);
[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")]public static extern bool BringWindowToTop(IntPtr h);
public static string Cls(IntPtr h){var b=Marshal.AllocHGlobal(256);GetClassNameA(h,b,256);return Marshal.PtrToStringAnsi(b);}
public static string Ttl(IntPtr h){var sb=new StringBuilder(512);GetWindowTextA(h,sb,512);return sb.ToString();}
public static IntPtr Find(uint pid,string title){
  IntPtr f=IntPtr.Zero;
  EnumWindows(delegate(IntPtr h,IntPtr l){uint p;GetWindowThreadProcessId(h,out p);
    if(p!=pid)return true; var sb=new StringBuilder(512);GetWindowTextA(h,sb,512);
    if(sb.ToString()==title){f=h;return false;} return true;},IntPtr.Zero);
  return f;}
}
'@

Get-Process -Name fsc-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
$env:FSC_RS_OUT = Join-Path $out 'saved.png'
$errLog = Join-Path $out 'diag.txt'
$p = Start-Process -FilePath (Join-Path $root 'target\debug\fsc-rs.exe') -WorkingDirectory $root -PassThru -RedirectStandardError $errLog -RedirectStandardOutput (Join-Path $out 'child.out')
Start-Sleep -Milliseconds 1500

$cx = [D]::GetSystemMetrics(76) + ([D]::GetSystemMetrics(78) / 2)
$cy = [D]::GetSystemMetrics(77) + ([D]::GetSystemMetrics(79) / 2)
$x0=[int]($cx-220);$y0=[int]($cy-140);$x1=[int]($cx+220);$y1=[int]($cy+140)
[void][D]::SetCursorPos($x0,$y0); Start-Sleep -Milliseconds 200
[D]::keybd_event(0x12,0x38,0,[IntPtr]::Zero);[D]::keybd_event(0x41,0x1E,0,[IntPtr]::Zero)
[D]::keybd_event(0x41,0x1E,2,[IntPtr]::Zero);[D]::keybd_event(0x12,0x38,2,[IntPtr]::Zero)
Start-Sleep -Milliseconds 1000
[D]::mouse_event(2,0,0,0,[IntPtr]::Zero);[void][D]::SetCursorPos($x1,$y1);Start-Sleep -Milliseconds 250
[D]::mouse_event(4,0,0,0,[IntPtr]::Zero);Start-Sleep -Milliseconds 1200

$prev = [D]::Find($p.Id,'FastStone Editor')
$draw = [D]::Find($p.Id,'FastStone Draw')
Write-Host ("prev=0x{0:X} draw=0x{1:X}" -f $prev,$draw)
Write-Host ("foreground BEFORE = 0x{0:X} cls={1} title='{2}'" -f [D]::GetForegroundWindow(),[D]::Cls([D]::GetForegroundWindow()),[D]::Ttl([D]::GetForegroundWindow()))

Write-Host "--- SetForegroundWindow(preview) -> $([D]::SetForegroundWindow($prev))"
Write-Host ("BringWindowToTop -> {0}" -f [D]::BringWindowToTop($prev))
Start-Sleep -Milliseconds 400
Write-Host ("foreground AFTER  = 0x{0:X} cls={1}" -f [D]::GetForegroundWindow(),[D]::Cls([D]::GetForegroundWindow()))

Write-Host "--- press D, then Escape"
# D: vk 0x44, scan 0x20. Flags 0 = key down, 2 = KEYEVENTF_KEYUP.
[D]::keybd_event(0x44,0x20,0,[IntPtr]::Zero);[D]::keybd_event(0x44,0x20,2,[IntPtr]::Zero)
Start-Sleep -Milliseconds 1200
Write-Host ("draw visible after D = {0}" -f [D]::IsWindowVisible($draw))
[D]::keybd_event(0x1B,0x01,0,[IntPtr]::Zero);[D]::keybd_event(0x1B,0x01,2,[IntPtr]::Zero)
Start-Sleep -Milliseconds 800
Write-Host ("draw visible after Esc = {0}" -f [D]::IsWindowVisible($draw))
Write-Host ("preview visible = {0}" -f [D]::IsWindowVisible($prev))

Write-Host "--- stderr ---"
Get-Content $errLog | Where-Object { $_ -match 'preview|draw|capture' } | Select-Object -Last 12
Stop-Process -Name fsc-rs -Force -ErrorAction SilentlyContinue
