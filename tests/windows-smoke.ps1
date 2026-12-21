# End-to-end test with the synthetic demo vault. Run from PowerShell 7 after
# `cargo build --release`, with no other BitTypeRS or KeePassXC holding Ctrl+Shift+K.
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class Lab {
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out RECT r);
 public struct RECT { public int L, T, R, B; }
}
"@
# It steals focus for a minute, so it refuses to run over a fullscreen app (a game).
$fg=[Lab]::GetForegroundWindow(); $rect=[Lab+RECT]::new(); $null=[Lab]::GetWindowRect($fg,[ref]$rect)
$screen=[Windows.Forms.Screen]::FromHandle($fg).Bounds
if($args -notcontains '-Force' -and ($rect.R-$rect.L) -ge $screen.Width -and ($rect.B-$rect.T) -ge $screen.Height){
 Write-Output 'Skipped: a fullscreen window has focus. Pass -Force to run anyway.'
 exit 0
}
function Wait-UI([int]$ms){
 $end=(Get-Date).AddMilliseconds($ms)
 while((Get-Date) -lt $end){[Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 20}
}
function Get-Picker {
 $window=[Lab]::GetForegroundWindow()
 [uint32]$owner=0
 $null=[Lab]::GetWindowThreadProcessId($window,[ref]$owner)
 $process=Get-Process -Id $owner -ErrorAction SilentlyContinue
 if($process.ProcessName -ne 'bittypers'){return $null}
 $window
}
$ErrorActionPreference='Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
$out="$env:TEMP\bittypers-demo-$PID-out.txt"
$err="$env:TEMP\bittypers-demo-$PID-err.txt"
$proc=Start-Process -FilePath "$PWD\target\release\bittypers.exe" -ArgumentList '--demo' -RedirectStandardOutput $out -RedirectStandardError $err -PassThru
try {
 $deadline = (Get-Date).AddSeconds(5)
 while (!(Select-String -Quiet -SimpleMatch 'Ready.' -Path $out)) {
    if ($proc.HasExited -or (Get-Date) -ge $deadline) {
       throw 'Demo could not register its shortcuts. Check the error output.'
    }
    Start-Sleep -Milliseconds 100
 }
 $form=[Windows.Forms.Form]::new()
 $form.Text="GitHub - Sign in"
 $a=[Windows.Forms.TextBox]::new()
 $b=[Windows.Forms.TextBox]::new()
 $b.Top=50
 $form.Controls.AddRange(@($a,$b))
 $form.Show()
 function Focus-Form {
    $form.Activate()
    $null=[Lab]::SetForegroundWindow($form.Handle)
    $null=$a.Focus()
    Wait-UI 150
    if([Lab]::GetForegroundWindow() -ne $form.Handle){throw 'Form not focused'}
 }
 function Open-Picker([string]$label) {
    [Windows.Forms.SendKeys]::SendWait('^+k')
    Wait-UI 900
    $picker=Get-Picker
    if(!$picker){throw "Picker not active ($label)"}
    $picker
 }
 function Send-PickerInput([string]$keys) {
    if(!(Get-Picker)){throw 'Picker lost focus'}
    [Windows.Forms.SendKeys]::SendWait($keys)
    Wait-UI 160
 }
 # label, window title, search, action, expected first field, expected second field
 $cases=@(
    @('second match','GitHub - Sign in','','{DOWN}{ENTER}','work@example.test','Demo+{Tab}42!'),
    @('remembered','GitHub - Sign in','','{ENTER}','work@example.test','Demo+{Tab}42!'),
    @('username only','GitHub - Sign in','personal','^1','personal@example.test',''),
    @('password only','GitHub - Sign in','','^2','DemoPersonal!',''),
    @('totp only','GitHub - Sign in','','^3','123456',''),
    @('cancel','GitHub - Sign in','','{ESC}','',''),
    @('site in title','Amazon.com: Sign-In','','^1','shopper@example.test',''),
    @('no match searches all','Unknown client','steam','^1','player@example.test',''),
    @('remembered from all','Unknown client','','^2','DemoStudio!',''),
    @('remembered after title change','Unknown client - Password','','^2','DemoStudio!',''),
    @('pick outside the matches','GitHub - Sign in','^fsteam','^1','player@example.test',''),
    @('remembered outside the matches','GitHub - Sign in','','^2','DemoStudio!','')
 )
 foreach($case in $cases){
    $label,$title,$search,$action,$expectedA,$expectedB=$case
    $form.Text=$title
    Focus-Form
    $current=Open-Picker $label
    if($label -eq 'username only'){ $usernamePicker=$current }
    if($label -eq 'password only' -and $current -ne $usernamePicker){
        throw 'The password step did not reuse the username picker'
    }
    if($search){Send-PickerInput $search}
    Send-PickerInput $action
    Wait-UI 1500
    if($a.Text -cne $expectedA -or $b.Text -cne $expectedB){throw "Unexpected result ($label): '$($a.Text)' '$($b.Text)'"}
    Write-Output "Passed $label"
    $a.Clear()
    $b.Clear()
 }

 # The picker stays open when another window takes focus, and the hotkey brings it back.
 $form.Text='GitHub - Sign in'
 Focus-Form
 $first=Open-Picker 'stays open'
 Focus-Form
 Wait-UI 300
 if(!(Get-Process bittypers | Where-Object Id -ne $proc.Id)){throw 'Picker closed when it lost focus'}
 $second=Open-Picker 'refocus'
 if($second -ne $first){throw 'Hotkey opened a second picker instead of reusing the first'}
 Send-PickerInput '^1'
 Wait-UI 1500
 if($a.Text -cne 'player@example.test'){throw "Unexpected result (stays open): '$($a.Text)'"}
 Write-Output 'Passed stays open and refocuses'
} finally {
 if($form){$form.Close()}
 Get-Process bittypers -ErrorAction SilentlyContinue | Stop-Process -Force
 Get-Content $out,$err
}
