; Phosphor for Windows: a Setup.exe made with Inno Setup (preinstalled on GitHub's Windows machines).
; Built by .github/workflows/windows.yml from the packaged folder:
;   ISCC /DAppVersion=0.2.95 /DSourceDir=dist\Phosphor /Odist scripts\windows\phosphor.iss
; Installs for the current user (no admin prompt) into their own Programs folder, where Phosphor's updater can
; replace its files. Start menu shortcut, optional desktop shortcut, .phosphor projects open in Phosphor, uninstaller.
; The `phosphor` command (Phosphor.com runs Phosphor.exe and waits, so `phosphor ctl list` works in a terminal): the
; install folder is added to the user's PATH unless that box is unticked, and taken out again on uninstall.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\Phosphor"
#endif

[Setup]
AppId={{6A0C2E4B-5D1F-4E8A-9C3B-7F2D1E0A9B54}
AppName=Phosphor VJ
AppVersion={#AppVersion}
AppPublisher=Phosphor
AppPublisherURL=https://phosphorvj.com
AppSupportURL=https://github.com/gworkshopapps/phosphor/issues
DefaultDirName={localappdata}\Programs\Phosphor
DefaultGroupName=Phosphor VJ
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=Phosphor-windows-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\Phosphor.exe
SetupIconFile=..\..\assets\icon.ico
; (force: the watchdog beside Phosphor has no window to ask, and "yes" gave up at once. Phosphor itself is asked, saves
; its work and quits.)
CloseApplications=force
ChangesAssociations=yes
ChangesEnvironment=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "addtopath"; Description: "Add the phosphor command to the command line (PATH), for scripts and AI tools"; GroupDescription: "Command line:"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

; Shortcuts from before the name became Phosphor VJ (an update over an older install).
[InstallDelete]
Type: files; Name: "{userdesktop}\Phosphor.lnk"
Type: filesandordirs; Name: "{userprograms}\Phosphor"

[Icons]
Name: "{group}\Phosphor VJ"; Filename: "{app}\Phosphor.exe"
Name: "{group}\Uninstall Phosphor VJ"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Phosphor VJ"; Filename: "{app}\Phosphor.exe"; Tasks: desktopicon

[Registry]
; .phosphor projects open in Phosphor (per user).
Root: HKCU; Subkey: "Software\Classes\.phosphor"; ValueType: string; ValueData: "Phosphor.Project"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Phosphor.Project"; ValueType: string; ValueData: "Phosphor project"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Phosphor.Project\DefaultIcon"; ValueType: string; ValueData: "{app}\Phosphor.exe,0"
Root: HKCU; Subkey: "Software\Classes\Phosphor.Project\shell\open\command"; ValueType: string; ValueData: """{app}\Phosphor.exe"" ""%1"""
; Packed shows (.phosphorpack) too: Phosphor asks where to unpack, then opens the show.
Root: HKCU; Subkey: "Software\Classes\.phosphorpack"; ValueType: string; ValueData: "Phosphor.Pack"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Phosphor.Pack"; ValueType: string; ValueData: "Phosphor packed show"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Phosphor.Pack\DefaultIcon"; ValueType: string; ValueData: "{app}\Phosphor.exe,0"
Root: HKCU; Subkey: "Software\Classes\Phosphor.Pack\shell\open\command"; ValueType: string; ValueData: """{app}\Phosphor.exe"" ""%1"""

; The phosphor command: this folder on the user's PATH (once).
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NotOnPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\Phosphor.exe"; Description: "Open Phosphor now"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Files the updater leaves behind ("<name>.old" while the old ones were in use).
Type: files; Name: "{app}\*.old"
; "Start Phosphor at login" (it would call a program that is gone).
Type: files; Name: "{userstartup}\Phosphor.cmd"

[Code]
{ Is this folder on the user's PATH already? (An update doesn't add it twice.) }
function NotOnPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

{ Uninstall: the folder comes off the user's PATH again (the rest of PATH is left as it was). }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Dir: string;
  P: Integer;
begin
  if CurUninstallStep <> usPostUninstall then
    exit;
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
    exit;
  Dir := ExpandConstant('{app}');
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
  if P = 0 then
    exit;
  Path := ';' + Path + ';';
  Delete(Path, P, Length(Dir) + 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path);
end;
