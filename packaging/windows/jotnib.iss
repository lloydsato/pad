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
AppName=Jotnib
AppVersion={#Version}
AppVerName=Jotnib {#Version}
AppPublisher=The Jotnib contributors
AppPublisherURL=https://github.com/lloydsato/pad
AppSupportURL=https://github.com/lloydsato/pad/issues
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Jotnib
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
OutputBaseFilename=Jotnib-{#Version}-windows-{#Machine}-setup
SetupIconFile=..\icon\jotnib.ico
UninstallDisplayIcon={app}\jotnib.exe
UninstallDisplayName=Jotnib
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ChangesAssociations=yes
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "An icon on the &desktop"; Flags: unchecked
Name: "contextmenu"; Description: "“Open with &Jotnib” in the menu of files and folders"
Name: "path"; Description: "The command “jotnib” in &terminals"

[Files]
Source: "..\..\dist\Jotnib\jotnib.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Jotnib\jotnib.com"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Jotnib\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\Jotnib\Licenses.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Jotnib"; Filename: "{app}\jotnib.exe"; AppUserModelID: "io.github.lloydsato.jotnib"
Name: "{autodesktop}\Jotnib"; Filename: "{app}\jotnib.exe"; AppUserModelID: "io.github.lloydsato.jotnib"; Tasks: desktopicon

[Registry]
; Jotnib is among the programs that the system offers for every file.
Root: HKA; Subkey: "Software\Classes\Applications\jotnib.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Jotnib"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\jotnib.exe\shell\open\command"; ValueType: string; ValueData: """{app}\jotnib.exe"" ""%1"""; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\OpenWithList\jotnib.exe"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithJotnib"; ValueType: string; ValueData: "Open with &Jotnib"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithJotnib"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\jotnib.exe"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\OpenWithJotnib\command"; ValueType: string; ValueData: """{app}\jotnib.exe"" ""%1"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithJotnib"; ValueType: string; ValueData: "Open with &Jotnib"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithJotnib"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\jotnib.exe"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\OpenWithJotnib\command"; ValueType: string; ValueData: """{app}\jotnib.exe"" ""%1"""; Tasks: contextmenu

[Run]
Filename: "{app}\jotnib.exe"; Description: "Start Jotnib"; Flags: nowait postinstall skipifsilent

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
