# Test helper: drives only Arklight's own window (no screen capture, no global input).
# winprobe.ps1 list | shot <out.png> | type <text> | key <vk-hex>
param([string]$Cmd, [string]$Arg)
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Text; using System.Drawing; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class Probe {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] public static extern IntPtr GetForegroundWindow();
  public struct RECT { public int L, T, R, B; }
  public static List<IntPtr> Windows(uint pid) {
    var list = new List<IntPtr>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero);
    return list;
  }
  public static string Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r.L+","+r.T+" "+(r.R-r.L)+"x"+(r.B-r.T); }
  public static void Shot(IntPtr h, string path) {
    RECT r; GetWindowRect(h, out r);
    using (var bmp = new Bitmap(r.R - r.L, r.B - r.T)) using (var g = Graphics.FromImage(bmp)) {
      var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); bmp.Save(path);
    }
  }
}
"@
$p = Get-Process arklight -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { 'arklight not running'; exit 1 }
$wins = [Probe]::Windows([uint32]$p.Id)
switch ($Cmd) {
  'list' { foreach ($h in $wins) { "$h $([Probe]::Rect($h)) foreground=$($h -eq [Probe]::GetForegroundWindow())" } }
  'shot' { [Probe]::Shot($wins[0], $Arg); "saved $Arg" }
  'type' { foreach ($c in $Arg.ToCharArray()) { [void][Probe]::PostMessage($wins[0], 0x0102, [IntPtr][int]$c, [IntPtr]1); Start-Sleep -Milliseconds 30 } }
  'key'  { $vk = [IntPtr][Convert]::ToInt32($Arg, 16); [void][Probe]::PostMessage($wins[0], 0x0100, $vk, [IntPtr]1); [void][Probe]::PostMessage($wins[0], 0x0101, $vk, [IntPtr]0xC0000001) }
}
