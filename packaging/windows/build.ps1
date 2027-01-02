# Builds dist\OpenPad-<version>-windows-<machine>.zip, and an installer if Inno Setup
# is there.
#
#   packaging\windows\build.ps1 [-Machine aarch64]
#
# Needs the C++ tools of Visual Studio with a Windows SDK.
param([ValidateSet("x86_64", "aarch64")][string]$Machine = "x86_64")
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Join-Path $PSScriptRoot "..\..")

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
$target = "$Machine-pc-windows-msvc"
# Nothing else has to be installed for OpenPad++.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
rustup target add $target
cargo build --release --locked -p openpad -p openpad-command --target $target

$output = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$folder = "dist\OpenPad"
if (Test-Path $folder) { Remove-Item -Recurse $folder }
New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item "$output\$target\release\openpad.exe" $folder
# Terminals look for this one first.
Copy-Item "$output\$target\release\openpad-command.exe" "$folder\openpad.com"
Copy-Item LICENSE "$folder\LICENSE.txt"
python packaging\licenses.py "$folder\Licenses.txt" $target
Compress-Archive -Force -Path $folder -DestinationPath "dist\OpenPad-$version-windows-$Machine.zip"

$places = "${env:ProgramFiles}\Inno Setup*", "${env:ProgramFiles(x86)}\Inno Setup*"
$compiler = Get-ChildItem -Path $places -Filter ISCC.exe -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
if ($compiler) {
    & $compiler.FullName /Qp "/DVersion=$version" "/DMachine=$Machine" packaging\windows\openpad.iss
} else {
    Write-Host "There is no Inno Setup, so there is only the archive."
}
Get-ChildItem dist
