# Checks that the master password prompt keeps every character Windows types, including
# AltGr results (@ # [ ] €) and dead-key results (é, ') that egui used to drop. Requires a second display. Run from
# PowerShell 7 after `cargo build --release`. It posts WM_CHAR messages to the prompt, so it
# never takes the keyboard focus and is safe to run while you work or play.
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class Typing {
 public delegate bool P(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
 public static IntPtr Find(uint pid) {
  IntPtr found = IntPtr.Zero;
  EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var c = new StringBuilder(64); GetClassName(h, c, 64);
   if (p == pid && IsWindowVisible(h) && c.ToString() == "BitTypeRS.Direct2D") { found = h; return false; } return true; }, IntPtr.Zero);
  return found;
 }
}
"@
$ErrorActionPreference = 'Stop'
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
    Start-Sleep -Milliseconds 200
    $null = [Typing]::PostMessageW($window, 0x0100, [IntPtr]0x0D, [IntPtr]0x001C0001)
    $null = [Typing]::PostMessageW($window, 0x0101, [IntPtr]0x0D, [IntPtr]0xC01C0001)
    if (!$prompt.WaitForExit(4000)) { throw 'Enter did not submit the prompt.' }
    $got = $prompt.StandardOutput.ReadToEnd().TrimEnd("`r", "`n")
} finally {
    if (!$prompt.HasExited) { $prompt.Kill() }
}
$codes = { param($s) ($s.ToCharArray() | ForEach-Object { 'U+{0:X4}' -f [int]$_ }) -join ' ' }
if ($got -cne $expected) { throw "Typed text changed.`n expected $(& $codes $expected)`n got      $(& $codes $got)" }
Write-Output "Passed: the prompt returned all $($expected.Length) typed characters, AltGr and dead keys included."
