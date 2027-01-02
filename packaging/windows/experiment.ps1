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

Add-Type -Namespace Pad -Name More -MemberDefinition @"
[StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; public override string ToString() { return Left + "," + Top + " to " + Right + "," + Bottom; } }
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
[DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
[DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, ref long point);
[DllImport("user32.dll")] public static extern int GetWindowRgnBox(IntPtr window, out Rect rect);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
[DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr window, uint what);
[DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window, int what, out Rect rect, int size);
"@
function Name-At([int]$x, [int]$y) {
    $there = [Pad.More]::GetAncestor([Pad.Ask]::WindowFromPoint(([long]$y -shl 32) -bor [long]$x), 2)
    $name = [System.Text.StringBuilder]::new(200)
    [Pad.Ask]::GetClassName($there, $name, 200) | Out-Null
    "$name"
}
function Look([string]$what, [IntPtr]$window) {
    Write-Host "== $what"
    [Pad.More]::ShowWindow($window, 3) | Out-Null
    Start-Sleep 2
    $rect = [Pad.More+Rect]::new()
    [Pad.More]::GetWindowRect($window, [ref]$rect) | Out-Null
    Write-Host "        window $rect"
    [Pad.More]::GetClientRect($window, [ref]$rect) | Out-Null
    $at = [long]0
    [Pad.More]::ClientToScreen($window, [ref]$at) | Out-Null
    Write-Host "        inside $rect from $([int]($at -band 0xffffffff)),$([int]($at -shr 32))"
    [Pad.More]::DwmGetWindowAttribute($window, 9, [ref]$rect, 16) | Out-Null
    Write-Host "        frame $rect"
    Write-Host "        region $([Pad.More]::GetWindowRgnBox($window, [ref]$rect)) $rect"
    foreach ($x in 0, 900, 1919) { Write-Host "        at $x`: $((0..3 | ForEach-Object { Name-At $x $_ }) -join ' | ')" }
    foreach ($y in 500) { Write-Host "        left and right: $(Name-At 0 $y) | $(Name-At 1919 $y), below $((1030..1033 | ForEach-Object { Name-At 900 $_ }) -join ' | ')" }
    Take-Picture ($what -replace "[^a-z0-9]+", "-") 0
}
Start-Process "$folder\pad.exe"
Soon 20 { Get-PadWindow } | Out-Null
Start-Sleep 2
Look "pad" (Handle)
Get-Process pad | Stop-Process
Start-Process notepad
Start-Sleep 4
$notepad = Get-Process notepad | Where-Object MainWindowHandle | Select-Object -First 1
Look "notepad" $notepad.MainWindowHandle
$notepad | Stop-Process
Start-Process explorer "C:\"
Start-Sleep 4
$all = [System.Windows.Automation.Condition]::TrueCondition
$folderWindow = [System.Windows.Automation.AutomationElement]::RootElement.FindAll("Children", $all) | Where-Object { $_.Current.ClassName -eq "CabinetWClass" } | Select-Object -First 1
Look "explorer" ([IntPtr]$folderWindow.Current.NativeWindowHandle)
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
if (Test-Path $edge) {
    Start-Process $edge "--no-first-run about:blank"
    Start-Sleep 6
    $window = [System.Windows.Automation.AutomationElement]::RootElement.FindAll("Children", $all) | Where-Object { $_.Current.ClassName -eq "Chrome_WidgetWin_1" } | Select-Object -First 1
    Look "edge" ([IntPtr]$window.Current.NativeWindowHandle)
}
