# Checks that the master password prompt keeps every character Windows types, including
# AltGr results (@ # [ ] €) and dead-key results (é, ') that egui used to drop, and that
# holding Tab or clicking the eye shows the password without changing it. A plain backdrop
# covers the second display while it runs, so the pixel comparison is stable. Requires a second display. Run from
# PowerShell 7 after `cargo build --release`. It posts WM_CHAR messages to the prompt, so it
# never takes the keyboard focus and is safe to run while you work or play.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class Typing {
 public delegate bool P(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left, top, right, bottom; }
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
 [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int mode);
 [DllImport("user32.dll")] public static extern bool UpdateWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool DestroyWindow(IntPtr h);
 [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr CreateWindowExW(int ex, string c, string t, uint s, int x, int y, int w, int h, IntPtr p, IntPtr m, IntPtr i, IntPtr a);
 public static int Changed(byte[] a, byte[] b) {
  int n = 0;
  for (int i = 0; i < a.Length; i += 4) if (Math.Abs(a[i] - b[i]) + Math.Abs(a[i + 1] - b[i + 1]) + Math.Abs(a[i + 2] - b[i + 2]) > 60) n++;
  return n;
 }
 public static IntPtr Find(uint pid) {
  IntPtr found = IntPtr.Zero;
  EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var c = new StringBuilder(64); GetClassName(h, c, 64);
   if (p == pid && IsWindowVisible(h) && c.ToString() == "BitTypeRS.Direct2D") { found = h; return false; } return true; }, IntPtr.Zero);
  return found;
 }
}
"@
$ErrorActionPreference = 'Stop'
# Pixels of the password text area (44..584 x 14..44 in window units), BGRA.
function Get-Field([IntPtr]$h) {
    $r = [Typing+Rect]::new(); $null = [Typing]::GetWindowRect($h, [ref]$r); $k = [Typing]::GetDpiForWindow($h) / 96.0
    $w = [int](540 * $k); $ht = [int](30 * $k)
    $bmp = [Drawing.Bitmap]::new($w, $ht)
    try {
        $g = [Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($r.left + [int](44 * $k), $r.top + [int](14 * $k), 0, 0, $bmp.Size); $g.Dispose()
        $d = $bmp.LockBits([Drawing.Rectangle]::new(0, 0, $w, $ht), 'ReadOnly', 'Format32bppArgb')
        $b = [byte[]]::new($d.Stride * $ht); [Runtime.InteropServices.Marshal]::Copy($d.Scan0, $b, 0, $b.Length); $bmp.UnlockBits($d)
        , $b
    } finally { $bmp.Dispose() }
}
$previous = [Typing]::SetThreadDpiAwarenessContext([IntPtr](-4))
$secondary = [Windows.Forms.Screen]::AllScreens | Where-Object { !$_.Primary } | Select-Object -First 1
if (!$secondary) { throw 'A second monitor is required' }
$area = $secondary.WorkingArea
# Topmost, no-activate tool window. The prompt opens later, so it stays above it.
$backdrop = [Typing]::CreateWindowExW(0x08000088, 'STATIC', 'Typing test backdrop', [uint32]2147483648, $area.Left, $area.Top, $area.Width, $area.Height, 0, 0, 0, 0)
$null = [Typing]::ShowWindow($backdrop, 4); $null = [Typing]::UpdateWindow($backdrop)
$exe = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\bittypers.exe'
$expected = 'p@ss#[' + [char]0x20AC + ']' + [char]0xE9 + "'x ~"
$info = [Diagnostics.ProcessStartInfo]::new($exe, '--unlock-secondary')
$info.CreateNoWindow = $true
$info.Environment.Remove('BITTYPERS_BENCH_FOCUS') | Out-Null
$info.RedirectStandardInput = $true; $info.RedirectStandardOutput = $true; $info.UseShellExecute = $false
$info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
$prompt = [Diagnostics.Process]::Start($info)
try {
    $prompt.StandardInput.WriteLine((@{ email = 'me@example.test'; server = 'vault.example.test'; problem = ''; window = 0 } | ConvertTo-Json -Compress))
    $prompt.StandardInput.Close()
    $window = [IntPtr]::Zero; $deadline = (Get-Date).AddSeconds(5)
    while ($window -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100; $window = [Typing]::Find([uint32]$prompt.Id) }
    if ($window -eq [IntPtr]::Zero) { throw 'The prompt window did not appear.' }
    Start-Sleep -Milliseconds 500
    # Exercise selection movement and deletion before entering the Unicode case.
    foreach ($c in 'xy'.ToCharArray()) { $null = [Typing]::PostMessageW($window, 0x0102, [IntPtr][int]$c, [IntPtr]1) }
    $null = [Typing]::PostMessageW($window,0x100,[IntPtr]0x25,[IntPtr]1) # Left
    $null = [Typing]::PostMessageW($window,0x100,[IntPtr]0x2e,[IntPtr]1) # Delete
    $null = [Typing]::PostMessageW($window,0x102,[IntPtr]8,[IntPtr]1)    # Backspace
    foreach ($c in $expected.ToCharArray()) { $null = [Typing]::PostMessageW($window, 0x0102, [IntPtr][int]$c, [IntPtr]1); Start-Sleep -Milliseconds 20 }
    Start-Sleep -Milliseconds 300
    $hidden = (Get-Field $window)
    $null = [Typing]::PostMessageW($window, 0x0100, [IntPtr]0x09, [IntPtr]0x000F0001) # Tab down
    Start-Sleep -Milliseconds 300
    $peek = (Get-Field $window)
    $null = [Typing]::PostMessageW($window, 0x0101, [IntPtr]0x09, [IntPtr]0xC00F0001) # Tab up
    Start-Sleep -Milliseconds 300
    $released = (Get-Field $window)
    $k = [Typing]::GetDpiForWindow($window) / 96.0
    $eye = [IntPtr](([int](27 * $k) -shl 16) -bor [int](604 * $k))
    $null = [Typing]::PostMessageW($window, 0x0201, [IntPtr]1, $eye)
    Start-Sleep -Milliseconds 300
    $shown = (Get-Field $window)
    $null = [Typing]::PostMessageW($window, 0x0201, [IntPtr]1, $eye)
    Start-Sleep -Milliseconds 300
    $again = (Get-Field $window)
    $diff = @{ peek = [Typing]::Changed($hidden, $peek); released = [Typing]::Changed($hidden, $released); shown = [Typing]::Changed($hidden, $shown); again = [Typing]::Changed($hidden, $again); same = [Typing]::Changed($peek, $shown) }
    if ($diff.peek -lt 50 -or $diff.shown -lt 50 -or $diff.released -gt 5 -or $diff.again -gt 5 -or $diff.same -gt 5) { throw "Reveal did not paint as expected (changed pixels: $($diff | ConvertTo-Json -Compress))" }
    if ([Typing]::GetForegroundWindow() -eq $window) { throw 'The prompt took the focus' }
    $null = [Typing]::PostMessageW($window, 0x0100, [IntPtr]0x0D, [IntPtr]0x001C0001)
    $null = [Typing]::PostMessageW($window, 0x0101, [IntPtr]0x0D, [IntPtr]0xC01C0001)
    if (!$prompt.WaitForExit(4000)) { throw 'Enter did not submit the prompt.' }
    $got = $prompt.StandardOutput.ReadToEnd().TrimEnd("`r", "`n")
} finally {
    if (!$prompt.HasExited) { $prompt.Kill() }
    $null = [Typing]::DestroyWindow($backdrop)
    $null = [Typing]::SetThreadDpiAwarenessContext($previous)
}
$codes = { param($s) ($s.ToCharArray() | ForEach-Object { 'U+{0:X4}' -f [int]$_ }) -join ' ' }
if ($got -cne $expected) { throw "Typed text changed.`n expected $(& $codes $expected)`n got      $(& $codes $got)" }
Write-Output "Passed: the prompt returned all $($expected.Length) typed characters, AltGr and dead keys included."
Write-Output "Passed: Tab and the eye showed the password and hid it again (changed pixels: $($diff | ConvertTo-Json -Compress))"
