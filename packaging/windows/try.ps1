# Installs OpenPad++ on a Windows computer that nobody sits at, uses it like a person
# would, and removes it again. Leaves pictures of everything, and what a screen
# reader is told, in dist\pictures.
#
#   $env:CI = 1; packaging\windows\try.ps1 dist\OpenPad-0.1.0-windows-x86_64-setup.exe
param([Parameter(Mandatory)][string]$Installer)
$Installer = (Resolve-Path $Installer).Path
Set-Location (Join-Path $PSScriptRoot "..\..")
. packaging\windows\hands.ps1

Step "The computer"
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version | Format-List
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { Write-Host "The screen stays as it is: $_" }
Take-Picture "00-before" 2
[System.Windows.Forms.SystemInformation]::VirtualScreen | Out-String

Step "Installing it"
Start-Process $Installer
$pages = "Select install mode", "Select Destination Location", "Select Additional Tasks", "Ready to Install", "Completing the OpenPad++ Setup Wizard"
foreach ($title in $pages) {
    Check "the page: $title" { Soon 40 { [bool](Read-Installer | Select-String -SimpleMatch $title) } }
    $name = "0$($pages.IndexOf($title) + 1)-installer"
    Take-Picture $name
    Read-Installer | Set-Content "$pictures\$name.txt"
    Press "{ENTER}"
}
$folder = "$env:LOCALAPPDATA\Programs\OpenPad"
Check "it is in its folder" { (Test-Path "$folder\openpad.exe") -and (Test-Path "$folder\openpad.com") }
Check "it is in the start menu" { Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\OpenPad.lnk" }
Check "it is in the menu of files" { (Get-ItemProperty -LiteralPath "HKCU:\Software\Classes\*\shell\OpenWithOpenPad\command").'(default)' -like "*openpad.exe*" }
Check "terminals find it" { (Get-ItemProperty HKCU:\Environment).Path -like "*$folder*" }

Step "The first start"
Check "a window opens" { Soon 30 { Get-OpenPadWindow } }
Take-Picture "10-first-start" 4
Told | Set-Content "$pictures\10-first-start.txt"
Check "the keyboard is in the text" { Soon 5 { Test-Focus "Document|Edit" } }

Step "Files, from a terminal"
$env:Path += ";$folder"
$notes = New-Item -ItemType Directory -Force "$work\notes"
Copy-Item -Recurse docs, crates\openpad-core\src\filter.rs, crates\openpad-core\themes $notes
$version = (Split-Path -Leaf $Installer) -replace "^OpenPad-(.+)-windows.*", '$1'
Check "the version" { (openpad --version) -eq "OpenPad++ $version" }
Check "and the same in the properties" { (Get-Item "$folder\openpad.exe").VersionInfo.ProductVersion -eq $version }
openpad "$notes" "$notes\docs\settings.md" "$notes\filter.rs"
Soon 10 { Hears "Close filter.rs" } | Out-Null
Check "they are open, in the order of asking" { Soon 5 { Test-Tabs "settings.md", "filter.rs" } }
$window = [IntPtr](Get-OpenPadWindow | Select-Object -First 1).Current.NativeWindowHandle
[OpenPad.Hands]::MoveWindow($window, 120, 60, 1280, 800, $true) | Out-Null
Take-Picture "11-files" 2
Told | Set-Content "$pictures\11-files.txt"
function Drag-To([string]$name, [string]$to) {
    $from = (Get-Button $name).Current.BoundingRectangle
    $place = (Get-Button $to).Current.BoundingRectangle
    Drag ($from.Left + 30) ($from.Top + 18) ($place.Left + 30) ($place.Top + 18)
}
Drag-To "settings.md" "filter.rs"
Check "tabs can be dragged" { Soon 5 { Test-Tabs "filter.rs", "settings.md" } }
Drag-To "settings.md" "filter.rs"
Check "and back again" { Soon 5 { Test-Tabs "settings.md", "filter.rs" } }
"through a pipe" | openpad -
Check "what is piped in" { Soon 5 { Hears "through a pipe" } }
Press "^w"
Take-Picture "12-question" 1
Told | Set-Content "$pictures\12-question.txt"
Check "a question can be answered" { Press-Button "Delete Note"; Soon 5 { -not (Hears "Close through a pipe") } }
Start-Process "$notes\docs\themes.md" -Verb OpenWithOpenPad
Check "the menu of files opens them" { Soon 10 { Hears "Close themes.md" } }
"one" | Set-Content "$work\message.txt"
$waiting = Start-Process "$folder\openpad.com" "--wait", "$work\message.txt" -PassThru -WindowStyle Hidden
Check "it is open" { Soon 5 { Hears "Close message.txt" } }
Check "it waits" { -not $waiting.HasExited }
Press "^w"
Check "and ends with the tab" { $waiting.WaitForExit(5000) }
# What can be seen in a real terminal.
$terminal = Start-Process cmd "/k title A terminal & cd /d $work & openpad --version & openpad --nonsense & openpad --help" -PassThru
Take-Picture "13-terminal" 3
Stop-Process $terminal

Step "The title bar"
function Test-Filled { [OpenPad.Hands]::IsZoomed([IntPtr](Get-OpenPadWindow | Select-Object -First 1).Current.NativeWindowHandle) }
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
$before = (Get-OpenPadWindow | Select-Object -First 1).Current.BoundingRectangle
$place = (Get-Button "Split Side by Side").Current.BoundingRectangle
Drag ($place.Left - 60) ($place.Top + 10) $place.Left ($place.Top + 50)
Check "it moves the window" {
    Soon 5 {
        $now = (Get-OpenPadWindow | Select-Object -First 1).Current.BoundingRectangle
        [Math]::Abs($now.Left - $before.Left - 60) -lt 8 -and [Math]::Abs($now.Top - $before.Top - 40) -lt 8
    }
}

Step "Writing and saving"
openpad "$notes\filter.rs"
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
Check "the settings open" { Soon 5 { (Get-OpenPadWindow).Current.Name -contains "Settings" } }
Check "the keyboard is in the list of sections" { Soon 5 { Test-Focus "TabItem" } }
Take-Picture "18-settings" 2
Told | Set-Content "$pictures\18-settings.txt"
Press "^w"

Step "Scripts"
$scripts = New-Item -ItemType Directory -Force "$env:APPDATA\OpenPad\scripts"
"# Puts brackets around every line.", '$input | ForEach-Object { "<$_>" }' | Set-Content "$scripts\In Brackets.ps1"
"# Takes its time.", "ping -n 600 127.0.0.1 | Out-Null" | Set-Content "$scripts\Slow.ps1"
$lines = "$work\lines.txt"
$first = "$([char]0xFC)ber"
[IO.File]::WriteAllText($lines, "$first`r`nzwei`r`n")
openpad $lines
Soon 5 { Hears "Close lines.txt" } | Out-Null
Press "^+p", "In Brackets", "{ENTER}"
Check "a script works on the text" { Soon 20 { Hears "In Brackets is done" } }
Press "^s"
Check "with its letters and line endings" { Soon 5 { [IO.File]::ReadAllText($lines) -ceq "<$first>`r`n<zwei>`r`n" } }
function Test-Slow { [bool](Get-CimInstance Win32_Process | Where-Object CommandLine -match "Slow\.ps1|PING.* 600") }
Press "^+p", "Slow", "{ENTER}"
Check "one that takes its time says so" { Soon 10 { Hears "Stop Slow" } }
Check "it runs" { Soon 10 { Test-Slow } }
# There is no black window for it.
Take-Picture "19-script"
Press-Button "Stop Slow"
Check "and can be stopped" { Soon 5 { -not (Test-Slow) } }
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
Check "it ends at once, without a question" { Soon 5 { -not (Get-Process openpad -ErrorAction SilentlyContinue) } }
Start-Process "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\OpenPad.lnk"
Check "it comes back" { Soon 20 { Get-OpenPadWindow } }
Check "with the note that is in no file" { Soon 5 { Hears "from nowhere" } }
Take-Picture "30-back" 2
Press-Button "Maximize"
Soon 5 { Test-Filled } | Out-Null
Take-Picture "31-maximized" 1
Click ([System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Right - 1) 0
Check "the corner of the screen closes it" { Soon 5 { -not (Get-Process openpad -ErrorAction SilentlyContinue) } }

Step "Removing it"
Start-Process "$folder\unins000.exe" "/VERYSILENT", "/SUPPRESSMSGBOXES" -Wait
Check "its folder is gone" { Soon 10 { -not (Test-Path $folder) } }
Check "it is in no menu any more" { -not (Test-Path -LiteralPath "HKCU:\Software\Classes\*\shell\OpenWithOpenPad") }
Check "terminals do not look for it any more" { (Get-ItemProperty HKCU:\Environment).Path -notlike "*$folder*" }
Check "the notes are still there" { Test-Path "$env:APPDATA\OpenPad\session.json" }

Write-Host "`n$($script:problems) problems"
exit [int]($script:problems -gt 0)
