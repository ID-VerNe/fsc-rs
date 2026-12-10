param([int]$Pid2)
Add-Type -TypeDefinition @'
using System;using System.Text;using System.Runtime.InteropServices;using System.Collections.Generic;
public class W2{
[DllImport("user32.dll")]public static extern bool EnumWindows(EnumWindowsProc cb,IntPtr l);
public delegate bool EnumWindowsProc(IntPtr h,IntPtr l);
[DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
[DllImport("user32.dll")]public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")]public static extern int GetClassNameA(IntPtr h,IntPtr b,int n);
[DllImport("user32.dll")]public static extern int GetWindowTextA(IntPtr h,StringBuilder s,int n);
public static List<string> All(uint pid){
  var res=new List<string>();
  EnumWindows(delegate(IntPtr h,IntPtr l){ uint p;GetWindowThreadProcessId(h,out p);
    if(p==pid){ var b=Marshal.AllocHGlobal(256);GetClassNameA(h,b,256);
      var sb=new StringBuilder(256);GetWindowTextA(h,sb,256);
      res.Add(h.ToString("X")+" vis="+IsWindowVisible(h)+" cls="+Marshal.PtrToStringAnsi(b)+" title='"+sb+"'"); }
    return true;},IntPtr.Zero);
  return res; }
}
'@
foreach($w in [W2]::All([uint32]$Pid2)){ Write-Host "  $w" }
