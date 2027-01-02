param([Parameter(Mandatory)][string]$Installer)
$Installer = (Resolve-Path $Installer).Path
Set-Location (Join-Path $PSScriptRoot "..\..")
. packaging\windows\hands.ps1
Add-Type -Namespace Pad -Name Ask -MemberDefinition @"
[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr window, uint what, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(long point);
[DllImport("user32.dll")] public static extern bool GetCursorPos(out long point);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr window, System.Text.StringBuilder name, int length);
"@
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { Write-Host "$_" }
Start-Process $Installer "/VERYSILENT", "/SUPPRESSMSGBOXES" -Wait
$folder = "$env:LOCALAPPDATA\Programs\Pad"
$right = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Right
function Handle { [IntPtr](Get-PadWindow | Select-Object -First 1).Current.NativeWindowHandle }
function Say-What([int]$x, [int]$y) {
    $at = ([long]$y -shl 32) -bor [long]$x
    $there = [Pad.Ask]::WindowFromPoint($at)
    $name = [System.Text.StringBuilder]::new(200)
    [Pad.Ask]::GetClassName($there, $name, 200) | Out-Null
    $now = [long]0
    [Pad.Ask]::GetCursorPos([ref]$now) | Out-Null
    $hit = [Pad.Ask]::SendMessage((Handle), 0x84, [IntPtr]::Zero, [IntPtr](($y -shl 16) -bor $x))
    Write-Host "        $x,$y`: window $there ($name), ours $(Handle), in front $([Pad.Ask]::GetForegroundWindow()), it says $hit, the mouse is at $($now -band 0xffffffff),$($now -shr 32)"
}
function Try-It([string]$what, [scriptblock]$do) {
    Write-Host "== $what"
    Start-Process "$folder\pad.exe"
    Soon 20 { Get-PadWindow } | Out-Null
    Start-Sleep 2
    [Pad.Hands]::MoveWindow((Handle), 120, 60, 1280, 800, $true) | Out-Null
    Start-Sleep 1
    try { & $do } catch { Write-Host "        $_" }
    if (Soon 4 { -not (Get-Process pad -ErrorAction SilentlyContinue) }) { Write-Host "   closed"; return }
    Write-Host "   STILL THERE"
    Told | Select-String "FOCUSED" | Write-Host
    Take-Picture ($what -replace "[^a-z0-9]+", "-") 0
    Get-Process pad -ErrorAction SilentlyContinue | Stop-Process
    Start-Sleep 1
}
function Click-Slowly([int]$x, [int]$y) {
    Move-Mouse $x $y
    Say-What $x $y
    Use-Mouse 2
    Say-What $x $y
    Use-Mouse 4
}
function Fill { Click-Button "Split Side by Side" -60 2; Soon 5 { [Pad.Hands]::IsZoomed((Handle)) } | Out-Null; Start-Sleep 1 }
Try-It "free, close with the mouse" { Click-Button "Close" }
Try-It "free, close by a screen reader" { Press-Button "Close" }
Try-It "filled by a double click, close with the mouse" { Fill; Click-Button "Close" }
Try-It "filled by a double click, the corner" { Fill; Click-Slowly ($right - 1) 0 }
Try-It "filled by a double click, near the corner" { Fill; Click-Slowly ($right - 4) 4 }
Try-It "filled by a double click, above the button" { Fill; Click-Slowly ($right - 24) 0 }
Try-It "filled by a screen reader, close with the mouse" { Press-Button "Maximize"; Start-Sleep 2; Click-Button "Close" }
Try-It "filled by a screen reader, the corner" { Press-Button "Maximize"; Start-Sleep 2; Click-Slowly ($right - 1) 0 }
Try-It "filled by a screen reader, with a press in the text" { Press-Button "Maximize"; Start-Sleep 2; Click 800 500; Click-Slowly ($right - 1) 0 }
