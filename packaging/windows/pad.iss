; The installer for Windows, made with Inno Setup. `build.ps1` calls it.
;
; Installs for one person without asking for an administrator.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Machine
  #define Machine "x86_64"
#endif

[Setup]
AppId={{6B5B8E1C-3C5E-4B0B-9B5E-2F0C7D1A9E34}
AppName=Pad
AppVersion={#Version}
AppVerName=Pad {#Version}
AppPublisher=The Pad contributors
AppPublisherURL=https://github.com/lloydsato/pad
AppSupportURL=https://github.com/lloydsato/pad/issues
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Pad
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
#if Machine == "aarch64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
OutputDir=..\..\dist
OutputBaseFilename=Pad-{#Version}-windows-{#Machine}-setup
SetupIconFile=..\icon\pad.ico
UninstallDisplayIcon={app}\pad.exe
UninstallDisplayName=Pad
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ChangesAssociations=yes
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "An icon on the &desktop"; Flags: unchecked
Name: "contextmenu"; Description: "“Open with &Pad” in the menu of files and folders"
Name: "path"; Description: "The command “pad” in &terminals"

[Files]
Source: "..\..\dist\Pad\pad.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Pad\pad.com"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Pad\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Pad\Licenses.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Pad"; Filename: "{app}\pad.exe"; AppUserModelID: "io.github.lloydsato.pad"
Name: "{autodesktop}\Pad"; Filename: "{app}\pad.exe"; AppUserModelID: "io.github.lloydsato.pad"; Tasks: desktopicon

[Registry]
; Pad is among the programs that the system offers for every file.
Root: HKA; Subkey: "Software\Classes\Applications\pad.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Pad"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\pad.exe\shell\open\command"; ValueType: string; ValueData: """{app}\pad.exe"" ""%1"""; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\OpenWithList\pad.exe"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithPad"; ValueType: string; ValueData: "Open with &Pad"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithPad"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\pad.exe"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithPad\command"; ValueType: string; ValueData: """{app}\pad.exe"" ""%1"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithPad"; ValueType: string; ValueData: "Open with &Pad"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithPad"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\pad.exe"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithPad\command"; ValueType: string; ValueData: """{app}\pad.exe"" ""%1"""; Tasks: contextmenu

[Run]
Filename: "{app}\pad.exe"; Description: "Start Pad"; Flags: nowait postinstall skipifsilent

[Code]
function PathKey: string;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

{ Adds the folder to PATH, or takes it out again. Nothing else changes. }
procedure ChangePath(Wanted: Boolean);
var
  Before, After, Folder: string;
begin
  if not RegQueryStringValue(HKA, PathKey, 'Path', Before) then
    Before := '';
  Folder := ExpandConstant('{app}');
  After := ';' + Before + ';';
  StringChangeEx(After, ';' + Folder + ';', ';', True);
  After := Copy(After, 2, Length(After) - 2);
  if Wanted then
  begin
    if (After <> '') and (After[Length(After)] <> ';') then
      After := After + ';';
    After := After + Folder;
  end;
  if After <> Before then
    RegWriteExpandStringValue(HKA, PathKey, 'Path', After);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    ChangePath(WizardIsTaskSelected('path'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    ChangePath(False);
end;
