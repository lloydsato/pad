# Installs Pad on a Windows computer that nobody sits at, uses it like a person
# would, and removes it again. Leaves pictures of everything, and what a screen
# reader is told, in dist\pictures.
#
#   $env:CI = 1; packaging\windows\try.ps1 dist\Pad-0.1.0-windows-x86_64-setup.exe
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = "Stop"
if (-not $env:CI) { throw "This is for computers that nobody uses. Set CI=1 if this is one." }
$Installer = (Resolve-Path $Installer).Path
Set-Location (Join-Path $PSScriptRoot "..\..")
$pictures = New-Item -ItemType Directory -Force "dist\pictures"
$work = New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP "pad-$PID")
$settings = "$env:APPDATA\Pad\settings.toml"
$script:problems = 0

Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type -Namespace Pad -Name Hands -MemberDefinition @"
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
    [Pad.Hands]::SetCursorPos($x - 3, $y + 2) | Out-Null
    Start-Sleep -Milliseconds 100
    [Pad.Hands]::SetCursorPos($x, $y) | Out-Null
    Start-Sleep -Milliseconds 200
}
function Use-Mouse([uint32]$what) {
    [Pad.Hands]::mouse_event($what, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 40
}
function Click([int]$x, [int]$y, [int]$times = 1) {
    Move-Mouse $x $y
    for ($n = 0; $n -lt $times; $n++) { Use-Mouse 2; Use-Mouse 4 }
}

# The windows of the app, the one in front first.
function Get-PadWindow {
    $ids = @((Get-Process pad -ErrorAction SilentlyContinue).Id)
    $all = [System.Windows.Automation.Condition]::TrueCondition
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $root.FindAll("Children", $all) | Where-Object { $_.Current.ProcessId -in $ids -and $_.Current.NativeWindowHandle }
}

function Get-Button([string]$name) {
    $named = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $name)
    $all = @((Get-PadWindow | Select-Object -First 1).FindAll("Descendants", $named))
    $seen = @($all | Where-Object { -not $_.Current.BoundingRectangle.IsEmpty })
    if ($all.Count -ne 1) {
        foreach ($one in $all) { Write-Host "        $name`: $($one.Current.FrameworkId) '$($one.Current.AutomationId)' $($one.Current.ClassName) $($one.Current.BoundingRectangle)" }
    }
    if (-not $seen) { throw "There is no button $name" }
    $seen[0]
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
    $window = Get-PadWindow | Select-Object -First 1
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
    $now.ProcessId -in @((Get-Process pad).Id) -and $now.ControlType.ProgrammaticName -match "\.($kind)$"
}

# The tabs in the title bar, and the same again in the sidebar.
function Test-Tabs([string[]]$names) {
    $closing = Told | Select-String "^ *Button 'Close (.+?)'" | ForEach-Object { $_.Matches[0].Groups[1].Value }
    "$closing" -eq "$names $names"
}

Step "The computer"
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version | Format-List
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { Write-Host "The screen stays as it is: $_" }
Take-Picture "00-before" 2
[System.Windows.Forms.SystemInformation]::VirtualScreen | Out-String

Step "Installing it"
Start-Process $Installer
$pages = "Select install mode", "Select Destination Location", "Select Additional Tasks", "Ready to Install", "Completing the Pad Setup Wizard"
foreach ($title in $pages) {
    Check "the page: $title" { Soon 40 { [bool](Read-Installer | Select-String -SimpleMatch $title) } }
    $name = "0$($pages.IndexOf($title) + 1)-installer"
    Take-Picture $name
    Read-Installer | Set-Content "$pictures\$name.txt"
    Press "{ENTER}"
}
$folder = "$env:LOCALAPPDATA\Programs\Pad"
Check "it is in its folder" { (Test-Path "$folder\pad.exe") -and (Test-Path "$folder\pad.com") }
Check "it is in the start menu" { Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Pad.lnk" }
Check "it is in the menu of files" { (Get-ItemProperty -LiteralPath "HKCU:\Software\Classes\*\shell\OpenWithPad\command").'(default)' -like "*pad.exe*" }
Check "terminals find it" { (Get-ItemProperty HKCU:\Environment).Path -like "*$folder*" }

Step "The first start"
Check "a window opens" { Soon 30 { Get-PadWindow } }
Take-Picture "10-first-start" 4
Told | Set-Content "$pictures\10-first-start.txt"
Check "the keyboard is in the text" { Soon 5 { Test-Focus "Document|Edit" } }

Step "Files, from a terminal"
$env:Path += ";$folder"
$notes = New-Item -ItemType Directory -Force "$work\notes"
Copy-Item -Recurse docs, crates\pad-core\src\filter.rs, crates\pad-core\themes $notes
$version = (Split-Path -Leaf $Installer) -replace "^Pad-(.+)-windows.*", '$1'
Check "the version" { (pad --version) -eq "Pad $version" }
Check "and the same in the properties" { (Get-Item "$folder\pad.exe").VersionInfo.ProductVersion -eq $version }
pad "$notes" "$notes\docs\settings.md" "$notes\filter.rs"
Soon 10 { Hears "Close filter.rs" } | Out-Null
Check "they are open, in the order of asking" { Soon 5 { Test-Tabs "settings.md", "filter.rs" } }
$window = [IntPtr](Get-PadWindow | Select-Object -First 1).Current.NativeWindowHandle
[Pad.Hands]::MoveWindow($window, 120, 60, 1280, 800, $true) | Out-Null
Take-Picture "11-files" 2
Told | Set-Content "$pictures\11-files.txt"
"through a pipe" | pad -
Check "what is piped in" { Soon 5 { Hears "through a pipe" } }
Press "^w"
Take-Picture "12-question" 1
Told | Set-Content "$pictures\12-question.txt"
Check "a question can be answered" { Press-Button "Delete Note"; Soon 5 { -not (Hears "Close through a pipe") } }
Start-Process "$notes\docs\themes.md" -Verb OpenWithPad
Check "the menu of files opens them" { Soon 10 { Hears "Close themes.md" } }
"one" | Set-Content "$work\message.txt"
$waiting = Start-Process "$folder\pad.com" "--wait", "$work\message.txt" -PassThru -WindowStyle Hidden
Check "it is open" { Soon 5 { Hears "Close message.txt" } }
Check "it waits" { -not $waiting.HasExited }
Press "^w"
Check "and ends with the tab" { $waiting.WaitForExit(5000) }
# What can be seen in a real terminal.
$terminal = Start-Process cmd "/k title A terminal & cd /d $work & pad --version & pad --nonsense & pad --help" -PassThru
Take-Picture "13-terminal" 3
Stop-Process $terminal

Step "The title bar"
function Test-Filled { [Pad.Hands]::IsZoomed([IntPtr](Get-PadWindow | Select-Object -First 1).Current.NativeWindowHandle) }
Click-Button "Split Side by Side" -60 2
Check "a double click makes the window fill the screen" { Soon 5 { Test-Filled } }
Take-Picture "13-maximized" 1
Click-Button "Split Side by Side" -60 2
Check "and another one gives it its size back" { Soon 5 { -not (Test-Filled) } }
Start-Sleep 1
Told | Set-Content "$pictures\13-restored.txt"
Click-Button "Maximize"
Check "so does the button" { Soon 5 { Test-Filled } }
Start-Sleep 1
Click-Button "Restore"
Check "with the mouse" { Soon 5 { -not (Test-Filled) } }
Press-Button "Maximize"
Check "and for a screen reader" { Soon 5 { Test-Filled } }
Press-Button "Restore"
Check "in both directions" { Soon 5 { -not (Test-Filled) } }
$before = (Get-PadWindow | Select-Object -First 1).Current.BoundingRectangle
$place = (Get-Button "Split Side by Side").Current.BoundingRectangle
Move-Mouse ($place.Left - 60) ($place.Top + 10)
Use-Mouse 2
foreach ($step in 1..10) { [Pad.Hands]::SetCursorPos($place.Left - 60 + 6 * $step, $place.Top + 10 + 4 * $step) | Out-Null; Start-Sleep -Milliseconds 30 }
Use-Mouse 4
Check "it moves the window" {
    Soon 5 {
        $now = (Get-PadWindow | Select-Object -First 1).Current.BoundingRectangle
        [Math]::Abs($now.Left - $before.Left - 60) -lt 8 -and [Math]::Abs($now.Top - $before.Top - 40) -lt 8
    }
}

Step "Writing and saving"
pad "$notes\filter.rs"
Start-Sleep 1
Press "^{HOME}", "// written by hand", "{ENTER}"
Take-Picture "14-written"
Press "^s"
Check "what was written is in the file" { Soon 5 { Select-String -Quiet "written by hand" "$notes\filter.rs" } }
Press "^f", "text"
Take-Picture "15-find"
Press "{ESC}", "^+p", "sort"
Take-Picture "16-palette"
Check "the keyboard is in the list of commands" { Soon 5 { Test-Focus "ListItem" } }
Told | Set-Content "$pictures\16-palette.txt"
Press "{ESC}", "{ESC}", "{F10}"
Take-Picture "17-menu"
Check "the keyboard is in the menu" { Soon 5 { Test-Focus "MenuItem" } }
Press "{ESC}", "^,"
Check "the settings open" { Soon 5 { (Get-PadWindow).Current.Name -contains "Settings" } }
Check "the keyboard is in the list of sections" { Soon 5 { Test-Focus "TabItem" } }
Take-Picture "18-settings" 2
Told | Set-Content "$pictures\18-settings.txt"
Press "^w"

Step "Themes"
$n = 0
foreach ($theme in "light Paper", "light Legal Pad", "light Steno", "dark Ink", "dark Graphite", "dark Blueprint") {
    $kind, $name = $theme -split " ", 2
    $n++
    "appearance = `"$kind`"`n$kind-theme = `"$name`"" | Set-Content $settings
    Take-Picture "2$n-$($name.ToLower().Replace(' ', '-'))" 2
}

Step "Quitting and coming back"
Press "^n", "from nowhere"
Start-Sleep 1
Press "^q"
Check "it ends at once, without a question" { Soon 5 { -not (Get-Process pad -ErrorAction SilentlyContinue) } }
Start-Process "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Pad.lnk"
Check "it comes back" { Soon 20 { Get-PadWindow } }
Check "with the note that is in no file" { Soon 5 { Hears "from nowhere" } }
Take-Picture "30-back" 2
Press-Button "Maximize"
Soon 5 { Test-Filled } | Out-Null
Take-Picture "31-maximized" 1
Click ([System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Right - 1) 0
Check "the corner of the screen closes it" { Soon 5 { -not (Get-Process pad -ErrorAction SilentlyContinue) } }

Step "Removing it"
Start-Process "$folder\unins000.exe" "/VERYSILENT", "/SUPPRESSMSGBOXES" -Wait
Check "its folder is gone" { Soon 10 { -not (Test-Path $folder) } }
Check "it is in no menu any more" { -not (Test-Path -LiteralPath "HKCU:\Software\Classes\*\shell\OpenWithPad") }
Check "terminals do not look for it any more" { (Get-ItemProperty HKCU:\Environment).Path -notlike "*$folder*" }
Check "the notes are still there" { Test-Path "$env:APPDATA\Pad\session.json" }

Write-Host "`n$($script:problems) problems"
exit [int]($script:problems -gt 0)
