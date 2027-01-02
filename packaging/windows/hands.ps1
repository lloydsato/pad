# What the scripts that use OpenPad++ on a Windows computer have in common: hands for
# the mouse and the keyboard, and ears for what screen readers are told. To be
# sourced in the folder of the project.
$ErrorActionPreference = "Stop"
if (-not $env:CI) { throw "This is for computers that nobody uses. Set CI=1 if this is one." }
$pictures = New-Item -ItemType Directory -Force "dist\pictures"
$work = New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP "openpad-$PID")
$settings = "$env:APPDATA\OpenPad\settings.toml"
$script:problems = 0

Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type -Namespace OpenPad -Name Hands -MemberDefinition @"
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr window, int x, int y, int width, int height, bool redraw);
[DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint what, int x, int y, uint data, UIntPtr extra);
"@

function Step([string]$what) { Write-Host "`n== $what" }

# Says whether something is as it should be.
function Check([string]$what, [scriptblock]$test) {
    $said = ""
    try { $good = & $test } catch { $good = $false; $said = "$_" }
    if ($good) {
        Write-Host "ok      $what"
    } else {
        $script:problems++
        Write-Host "NOT OK  $what`n        $said"
        $name = "not-ok-$($script:problems)"
        Take-Picture $name 0
        try { Told | Set-Content "$pictures\$name.txt" } catch { Write-Host "        $_" }
    }
}

# Waits up to so many seconds until something is so.
function Soon([int]$seconds, [scriptblock]$test) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        try { if (& $test) { return $true } } catch { }
        Start-Sleep -Milliseconds 200
    }
    return $false
}

function Take-Picture([string]$name, [double]$wait = 0.8) {
    Start-Sleep -Seconds $wait
    $screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bitmap = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    $bitmap.Save("$pictures\$name.png")
    $graphics.Dispose()
    $bitmap.Dispose()
}

function Press([string[]]$keys) {
    foreach ($key in $keys) {
        [System.Windows.Forms.SendKeys]::SendWait($key)
        Start-Sleep -Milliseconds 150
    }
}

function Move-Mouse([int]$x, [int]$y) {
    # Nothing notices a mouse that is suddenly somewhere else.
    [OpenPad.Hands]::SetCursorPos($x - 3, $y + 2) | Out-Null
    Start-Sleep -Milliseconds 100
    [OpenPad.Hands]::SetCursorPos($x, $y) | Out-Null
    Start-Sleep -Milliseconds 200
}
function Use-Mouse([uint32]$what) {
    [OpenPad.Hands]::mouse_event($what, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 40
}
function Click([int]$x, [int]$y, [int]$times = 1) {
    Move-Mouse $x $y
    for ($n = 0; $n -lt $times; $n++) { Use-Mouse 2; Use-Mouse 4 }
}
# Pulls something somewhere else, no faster than a hand would.
function Drag([int]$x, [int]$y, [int]$toX, [int]$toY) {
    Move-Mouse $x $y
    Use-Mouse 2
    foreach ($step in 1..10) {
        [OpenPad.Hands]::SetCursorPos($x + ($toX - $x) * $step / 10, $y + ($toY - $y) * $step / 10) | Out-Null
        Start-Sleep -Milliseconds 30
    }
    Use-Mouse 4
}

# The windows of the app, the one in front first.
function Get-OpenPadWindow {
    $ids = @((Get-Process openpad -ErrorAction SilentlyContinue).Id)
    $all = [System.Windows.Automation.Condition]::TrueCondition
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $root.FindAll("Children", $all) | Where-Object { $_.Current.ProcessId -in $ids -and $_.Current.NativeWindowHandle }
}

# Something by its name. Windows has an invisible title bar of its own for every
# window, with the name of the window and with buttons.
function Get-Button([string]$name) {
    $named = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $name)
    $all = (Get-OpenPadWindow | Select-Object -First 1).FindAll("Descendants", $named)
    $seen = $all | Where-Object {
        -not $_.Current.BoundingRectangle.IsEmpty -and $_.Current.ControlType -ne [System.Windows.Automation.ControlType]::TitleBar
    } | Select-Object -First 1
    if (-not $seen) { throw "There is no $name" }
    $seen
}

# Presses a button like a screen reader does.
function Press-Button([string]$name) {
    (Get-Button $name).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# The same with the mouse, or beside it.
function Click-Button([string]$name, [int]$beside = 0, [int]$times = 1) {
    $place = (Get-Button $name).Current.BoundingRectangle
    Click ($place.Left + $place.Width / 2 + $beside) ($place.Top + $place.Height / 2) $times
}

# Writes down what screen readers are told about something and all that is in it.
function Tell($element, [int]$depth = 0) {
    $now = $element.Current
    $line = "  " * $depth + $now.ControlType.ProgrammaticName.Replace("ControlType.", "") + " '$($now.Name)'"
    if ($now.HelpText) { $line += " help='$($now.HelpText)'" }
    if (-not $now.IsEnabled) { $line += " disabled" }
    if ($now.HasKeyboardFocus) { $line += " FOCUSED" }
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) { $line += " toggle=$($pattern.Current.ToggleState)" }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) { $line += " selected=$($pattern.Current.IsSelected)" }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) { $line += " $($pattern.Current.ExpandCollapseState)" }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) { $line += " value='$($pattern.Current.Value)'" }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern, [ref]$pattern)) {
        $said = $pattern.DocumentRange.GetText(80) -replace "\s+", " "
        $line += " text='$said'"
    }
    $line
    if ($depth -gt 20) { return }
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    for ($child = $walker.GetFirstChild($element); $child; $child = $walker.GetNextSibling($child)) { Tell $child ($depth + 1) }
}
function Told {
    $window = Get-OpenPadWindow | Select-Object -First 1
    if ($window) { Tell $window } else { "There is no window" }
}
function Hears([string]$what) { [bool](Told | Select-String -SimpleMatch $what) }

# What the installer shows.
function Read-Installer {
    $all = [System.Windows.Automation.Condition]::TrueCondition
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $root.FindAll("Children", $all) | Where-Object { $_.Current.Name -like "*Setup*" } | ForEach-Object { Tell $_ }
}

# Where the keyboard is, asked like a screen reader does.
function Test-Focus([string]$kind) {
    $now = [System.Windows.Automation.AutomationElement]::FocusedElement.Current
    $now.ProcessId -in @((Get-Process openpad).Id) -and $now.ControlType.ProgrammaticName -match "\.($kind)$"
}

# The tabs in the title bar, and the same again in the sidebar.
function Test-Tabs([string[]]$names) {
    $closing = Told | Select-String "^ *Button 'Close (.+?)'" | ForEach-Object { $_.Matches[0].Groups[1].Value }
    "$closing" -eq "$names $names"
}
