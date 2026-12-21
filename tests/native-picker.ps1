# Windows 11 integration test. Needs a secondary display and transparency enabled.
# Messages go only to synthetic test windows. No vault, global hotkey or SendKeys.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class NativePickerTest {
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h,int m,IntPtr wp,IntPtr lp);
 [DllImport("user32.dll")] public static extern bool DestroyWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int mode);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr h);
 [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr h,IntPtr dc);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h,int id);
 [DllImport("user32.dll")] public static extern bool UpdateWindow(IntPtr h);
 [DllImport("user32.dll")] static extern int FillRect(IntPtr dc,ref Rect rect,IntPtr brush);
 [DllImport("gdi32.dll")] static extern IntPtr CreateSolidBrush(int color);
 [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr obj);
 [DllImport("gdi32.dll")] static extern int GetPixel(IntPtr dc,int x,int y);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr CreateWindowExW(int ex,string c,string title,uint style,int x,int y,int w,int h,IntPtr parent,IntPtr menu,IntPtr instance,IntPtr arg);
 public static IntPtr Background(int x,int y,int w,int h){
    return CreateWindowExW(0x08000088,"STATIC","Backdrop test",0x80000000,x,y,w,h,IntPtr.Zero,IntPtr.Zero,IntPtr.Zero,IntPtr.Zero);
 }
 public static void Pattern(IntPtr h,int width,int height,int mode){
    var dc=GetDC(h); var red=CreateSolidBrush(0x2040ff); var blue=CreateSolidBrush(0xff4020);
    try {
      for(int x=0;x<width;x+=4) {
        bool b=mode==2?(x/4)%2==1:(x>=width/2)^(mode==1);
        var r=new Rect{left=x,right=x+4,top=0,bottom=height};
        FillRect(dc,ref r,b?blue:red);
      }
    } finally { DeleteObject(red); DeleteObject(blue); ReleaseDC(h,dc); }
 }
 public static int Chroma(int x,int y) {
    var dc=GetDC(IntPtr.Zero);
    try {int pixel=GetPixel(dc,x,y);return (pixel & 255)-((pixel>>16)&255);}
    finally {ReleaseDC(IntPtr.Zero,dc);}
 }
}
"@
function Get-TestRect([IntPtr]$Handle) {
    $rect=[NativePickerTest+Rect]::new()
    if (![NativePickerTest]::GetWindowRect($Handle,[ref]$rect) -or $rect.left -lt $area.Left -or $rect.right -gt $area.Right -or $rect.top -lt $area.Top -or $rect.bottom -gt $area.Bottom) {
        throw 'Test window outside the secondary display'
    }
    $rect
}
function Send-TestMessage([int]$Message,[int]$Key,[int]$Point=1) {
    if (![NativePickerTest]::PostMessageW($window,$Message,[IntPtr]$Key,[IntPtr]$Point)) {throw 'Could not deliver a test message'}
}
function Open-TestPicker([int]$Epoch) {
    $aim=@{seq=$Epoch;title='Picker test';exe='example.exe';window=0;matches=@();previous=$null}
    $child.StandardInput.WriteLine((@{aim=$aim} | ConvertTo-Json -Compress -Depth 4))
    $child.StandardInput.Flush()
    $line=$child.StandardError.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(5)).GetAwaiter().GetResult()
    if($line -notmatch "^$Epoch flush "){throw "Missing visible frame ($line)"}
    $child.Refresh()
    if ($child.MainWindowHandle -eq [IntPtr]::Zero) {throw 'Visible picker not found'}
    $child.MainWindowHandle
}
function Read-TestPick([string]$Id,[string]$Template) {
    $line=$child.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(3)).GetAwaiter().GetResult()
    $pick=$line | ConvertFrom-Json
    if($pick.id -ne $Id -or $pick.template -ne $Template -or [NativePickerTest]::IsWindowVisible($window)){throw "Unexpected choice or window still visible ($line)"}
}
$previous=[NativePickerTest]::SetThreadDpiAwarenessContext([IntPtr](-4))
$bg=[IntPtr]::Zero
$child=$null
try {
    $secondary=[Windows.Forms.Screen]::AllScreens | Where-Object { !$_.Primary } | Select-Object -First 1
    if(!$secondary){throw 'A second monitor is required'}
    $area=$secondary.WorkingArea
    $w=[Math]::Min(1400,$area.Width-40)
    $h=[Math]::Min(960,$area.Height-40)
    $bg=[NativePickerTest]::Background($area.Left+($area.Width-$w)/2,$area.Top+($area.Height-$h)/2,$w,$h)
    $null=Get-TestRect $bg
    $null=[NativePickerTest]::ShowWindow($bg,4)
    $null=[NativePickerTest]::UpdateWindow($bg)
    [NativePickerTest]::Pattern($bg,$w,$h,0)
    $exe=Join-Path $PSScriptRoot '..\target\release\bittypers.exe'
    $start=[Diagnostics.ProcessStartInfo]::new($exe,'--picker-secondary')
    $start.UseShellExecute=$false
    $start.CreateNoWindow=$true
    $start.RedirectStandardInput=$start.RedirectStandardOutput=$start.RedirectStandardError=$true
    $null=$start.Environment.Remove('BITTYPERS_BENCH_FOCUS')
    $start.Environment['BITTYPERS_BENCH_MANUAL']='1'
    $child=[Diagnostics.Process]::Start($start)
    $entries=foreach($n in 1..12){
        @{id="$n";name=if($n -eq 7){'Amber'}else{"Workspace $n"};user="person$n@example.test";folder='Demo';template='{USERNAME}{TAB}{PASSWORD}';rules=@();uris=@();url='';host=if($n -eq 2){'icon.example.test'}else{$null};totp=$true}
    }
    $child.StandardInput.WriteLine((@{entries=$entries;icons='';loading=$false}|ConvertTo-Json -Depth 5 -Compress))
    $window=Open-TestPicker 1
    $r=Get-TestRect $window
    $scale=[NativePickerTest]::GetDpiForWindow($window)/96.0
    foreach($mode in 0,1,2){
        [NativePickerTest]::Pattern($bg,$w,$h,$mode)
        Start-Sleep -Milliseconds 550
        $null=Get-TestRect $window
        if([NativePickerTest]::GetForegroundWindow() -eq $window){throw 'Unexpected activation'}
        $values=foreach($x in 220,319,420){[NativePickerTest]::Chroma($r.left+$x*$scale,$r.top+26*$scale)}
        if($mode -eq 2){
            if(($values|Where-Object {[Math]::Abs($_) -gt 14})){throw "Fine stripes were not blurred ($values)"}
        }else{
            $sign=1-2*$mode
            if($values[0]*$sign -lt 15 -or $values[2]*$sign -gt -15 -or [Math]::Abs($values[1]) -gt 14){throw "Backdrop did not follow the two colours ($values)"}
        }
        Write-Output "Pattern $mode passed. Red minus blue at three points = $values"
    }
    foreach($c in 'ambex'.ToCharArray()){Send-TestMessage 0x102 ([int]$c)}
    Send-TestMessage 0x102 8
    Send-TestMessage 0x102 114
    Send-TestMessage 0x100 13
    Read-TestPick '7' '{USERNAME}{TAB}{PASSWORD}'
    if((Open-TestPicker 2) -ne $window){throw 'Did not reuse picker'}
    Send-TestMessage 0x100 40
    Start-Sleep -Milliseconds 100
    [array]::Reverse($entries)
    $refresh=@{entries=$entries;aim=@{seq=2;title='Picker test';exe='example.exe';window=0;matches=@();previous=$null}}
    $child.StandardInput.WriteLine(($refresh | ConvertTo-Json -Compress -Depth 5))
    $child.StandardInput.Flush()
    Start-Sleep -Milliseconds 120
    $point=([int](417*$scale) -shl 16) -bor [int](473*$scale)
    Send-TestMessage 0x201 1 $point
    Read-TestPick '2' '{TOTP}'
    $null=Open-TestPicker 3
    $point=([int](183*$scale) -shl 16) -bor [int](90*$scale)
    Send-TestMessage 0x203 1 $point
    Read-TestPick '10' '{USERNAME}{TAB}{PASSWORD}'
    $child.StandardInput.Close()
    if(!$child.WaitForExit(2000)){throw 'Picker survived a closed pipe'}
    Write-Output 'Passed search correction, resizing, Enter, reopen, Down, refresh, TOTP click, double-click and hidden exit.'

    $start.Arguments='--notice-secondary'
    $child=[Diagnostics.Process]::Start($start)
    foreach($dismiss in 'Escape','Enter','Click','Close'){
        $line=$child.StandardError.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(5)).GetAwaiter().GetResult()
        if($line -notmatch '^0 flush '){throw "Missing notice frame ($line)"}
        $child.Refresh()
        $window=$child.MainWindowHandle
        $r=Get-TestRect $window
        if([NativePickerTest]::GetDlgItem($window,1) -ne [IntPtr]::Zero){throw 'Notice has an input field'}
        $scale=[NativePickerTest]::GetDpiForWindow($window)/96.0
        if(($r.bottom-$r.top)/$scale -lt 160){throw 'Shortcut warning did not wrap'}
        switch($dismiss){
            Escape {Send-TestMessage 0x100 27}
            Enter {Send-TestMessage 0x100 13}
            Click {
                $point=(($r.bottom-$r.top-[int](25*$scale)) -shl 16) -bor [int](570*$scale)
                Send-TestMessage 0x201 1 $point
            }
            Close {Send-TestMessage 0x10 0}
        }
    }
    foreach($screen in 'Lock test','Shortcut settings'){
        $line=$child.StandardError.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(5)).GetAwaiter().GetResult()
        if($line -notmatch '^0 flush '){throw "Missing $screen frame ($line)"}
    }
    $child.Refresh()
    $window=$child.MainWindowHandle
    $r=Get-TestRect $window
    if([NativePickerTest]::GetDlgItem($window,1) -ne [IntPtr]::Zero){throw 'Shortcut recorder has a text input'}
    Send-TestMessage 0x100 65
    Send-TestMessage 0x100 46
    Send-TestMessage 0x100 27
    if(!$child.WaitForExit(3000) -or $child.ExitCode -ne 0){throw 'Notice dismissal broke the tray loop'}
    Write-Output 'Passed repeated shortcut notices, Escape, Enter, Dismiss click, window close and tray lock.'
} finally {
    if($child -and !$child.HasExited){$child.Kill()}
    if($bg -ne [IntPtr]::Zero){$null=[NativePickerTest]::DestroyWindow($bg)}
    $null=[NativePickerTest]::SetThreadDpiAwarenessContext($previous)
}
