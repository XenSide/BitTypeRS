# Performance regression test with the synthetic demo vault. Run from PowerShell 7 after
# `cargo build --release`, with no other BitTypeRS or KeePassXC holding Ctrl+Shift+K.
# It briefly focuses its own window, so it refuses to run over a fullscreen app (a game).
# The window and the picker open on the second monitor when there is one.
param([switch]$Force)
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Perf {
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out RECT r);
 public struct RECT { public int L, T, R, B; }
}
"@
$ErrorActionPreference = 'Stop'
# Limits, with headroom over the numbers measured on the development PC.
$limits = @{ IdlePrivateMB = 8; IdleCpuMs = 0; OpenMs = 150; KeyCpuMs = 5; PickerPrivateMB = 20 }

$fg = [Perf]::GetForegroundWindow()
$r = [Perf+RECT]::new(); $null = [Perf]::GetWindowRect($fg, [ref]$r)
$screen = [Windows.Forms.Screen]::FromHandle($fg).Bounds
if (!$Force -and ($r.R - $r.L) -ge $screen.Width -and ($r.B - $r.T) -ge $screen.Height) {
    Write-Output 'Skipped: a fullscreen window has focus. Pass -Force to run anyway.'
    exit 0
}

Set-Location (Split-Path -Parent $PSScriptRoot)
$out = "$env:TEMP\bittypers-perf-$PID.txt"
$app = Start-Process "$PWD\target\release\bittypers.exe" -ArgumentList '--demo' -RedirectStandardOutput $out -PassThru
$form = $null
$failures = @()
function Check([string]$name, [double]$value, [double]$limit, [string]$unit) {
    $ok = $value -le $limit
    Write-Output ('{0,-36} {1,8:N1} {2,-3} (limit {3}) {4}' -f $name, $value, $unit, $limit, $(if ($ok) { 'ok' } else { 'FAIL' }))
    if (!$ok) { $script:failures += $name }
}
function Picker {
    [uint32]$owner = 0
    $null = [Perf]::GetWindowThreadProcessId([Perf]::GetForegroundWindow(), [ref]$owner)
    (Get-Process -Id $owner -ErrorAction SilentlyContinue).ProcessName -eq 'bittypers'
}
try {
    $deadline = (Get-Date).AddSeconds(5)
    while (!(Select-String -Quiet -SimpleMatch 'Ready.' -Path $out)) {
        if ($app.HasExited -or (Get-Date) -ge $deadline) { throw 'Demo did not start. Is Ctrl+Shift+K free?' }
        Start-Sleep -Milliseconds 100
    }
    Start-Sleep 2

    # 1. Waiting for the shortcut: no CPU and almost no memory.
    $app.Refresh(); $cpu = $app.TotalProcessorTime
    Start-Sleep 10
    $app.Refresh()
    Check 'idle CPU over 10 s' ($app.TotalProcessorTime - $cpu).TotalMilliseconds $limits.IdleCpuMs 'ms'
    Check 'idle private memory' ($app.PrivateMemorySize64 / 1MB) $limits.IdlePrivateMB 'MB'

    # 2. Shortcut to a focused picker, five times.
    $form = [Windows.Forms.Form]::new(); $form.Text = 'GitHub - Sign in'
    $secondary = [Windows.Forms.Screen]::AllScreens | Where-Object { !$_.Primary } | Select-Object -First 1
    if ($secondary) { $form.StartPosition = 'Manual'; $form.Location = $secondary.WorkingArea.Location + [Drawing.Size]::new(80, 80) }
    $form.Show()
    $times = foreach ($i in 1..5) {
        $null = [Perf]::SetForegroundWindow($form.Handle); [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 300
        $watch = [Diagnostics.Stopwatch]::StartNew()
        [Windows.Forms.SendKeys]::SendWait('^+k')
        while (!(Picker) -and $watch.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 5 }
        $watch.ElapsedMilliseconds
        Start-Sleep -Milliseconds 300
        if ($i -lt 5) { [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep -Milliseconds 500 }
    }
    Check 'shortcut to picker (median of 5)' (($times | Sort-Object)[2]) $limits.OpenMs 'ms'

    # 3. Open picker left alone: no CPU, and memory well under the old OpenGL picker's ~75 MB.
    $picker = Get-Process bittypers | Where-Object Id -ne $app.Id | Select-Object -First 1
    $cpu = $picker.TotalProcessorTime
    Start-Sleep 5; $picker.Refresh()
    Check 'open picker CPU over 5 s' ($picker.TotalProcessorTime - $cpu).TotalMilliseconds $limits.IdleCpuMs 'ms'
    Check 'open picker private memory' ($picker.PrivateMemorySize64 / 1MB) $limits.PickerPrivateMB 'MB'

    # 4. Moving the selection: CPU per keypress in the picker process.
    $cpu = $picker.TotalProcessorTime
    foreach ($i in 1..40) { [Windows.Forms.SendKeys]::SendWait($(if ($i % 2) { '{DOWN}' } else { '{UP}' })); Start-Sleep -Milliseconds 40 }
    Start-Sleep -Milliseconds 500; $picker.Refresh()
    Check 'picker CPU per keypress' (($picker.TotalProcessorTime - $cpu).TotalMilliseconds / 40) $limits.KeyCpuMs 'ms'

    # 5. After a choice the picker hides for 10 s for the next field: no CPU, then it exits.
    [Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep 2; $picker.Refresh()
    if ($picker.HasExited) { throw 'The picker exited instead of waiting hidden after a choice.' }
    $cpu = $picker.TotalProcessorTime
    Start-Sleep 5; $picker.Refresh()
    Check 'hidden picker CPU over 5 s' ($picker.TotalProcessorTime - $cpu).TotalMilliseconds $limits.IdleCpuMs 'ms'
    Check 'hidden picker private memory' ($picker.PrivateMemorySize64 / 1MB) $limits.PickerPrivateMB 'MB'
    $null = $picker.WaitForExit(6000)
    Check 'picker processes left after timeout' @(Get-Process bittypers | Where-Object Id -ne $app.Id).Count 0 ''

    # 6. Escape closes the picker at once and gives its memory back.
    $null = [Perf]::SetForegroundWindow($form.Handle); [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 300
    [Windows.Forms.SendKeys]::SendWait('^+k')
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (!(Picker) -and $watch.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 5 }
    Start-Sleep -Milliseconds 300
    [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 1
    Check 'picker processes left after Esc' @(Get-Process bittypers | Where-Object Id -ne $app.Id).Count 0 ''
    $app.Refresh()
    Check 'private memory after close' ($app.PrivateMemorySize64 / 1MB) $limits.IdlePrivateMB 'MB'
} finally {
    if ($form) { $form.Close() }
    $null = [Perf]::SetForegroundWindow($fg)
    Get-Process bittypers -ErrorAction SilentlyContinue | Where-Object { $_.Id -eq $app.Id -or $_.Parent.Id -eq $app.Id } | Stop-Process -Force
}
if ($failures) { throw "Performance regression: $($failures -join ', ')" }
Write-Output 'All performance checks passed.'
