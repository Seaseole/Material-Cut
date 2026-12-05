; ---------------------------------------------------------------------------
;  Material Cut - Windows installer (Inno Setup 6)
;
;  Build:  "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\material-cut.iss
;  or:     build-installer.bat   (builds the release binary first)
;
;  Output: dist\MaterialCut-<version>-Setup.exe
;
;  Defaults to a per-user install (no UAC prompt). Users can switch to an
;  all-users install from the wizard's "Select Setup Install Mode" page.
;
;  Version: pass /DMyAppVersion=<x.y.z> to override (build-installer.bat reads
;  it from Cargo.toml so the version lives in exactly one place).
; ---------------------------------------------------------------------------

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

; VersionInfoVersion / VersionInfoProductVersion only accept a numeric x.y.z.w
; version. Strip any Cargo pre-release suffix ("0.1.4-beta" -> "0.1.4"); the
; caller can pass a clean numeric version via /DMyVersionInfoVersion=<x.y.z>.
#ifndef MyVersionInfoVersion
  #if Pos("-", MyAppVersion)
    #define MyVersionInfoVersion Copy(MyAppVersion, 1, Pos("-", MyAppVersion) - 1)
  #else
    #define MyVersionInfoVersion MyAppVersion
  #endif
#endif

#define MyAppName        "Material Cut"
#define MyAppShortName   "MaterialCut"
#define MyAppPublisher   "Material Cut"
#define MyAppExeName     "material-cut.exe"
#define MyAppDescription "Glass & Sheet Cutting Optimizer"

; Paths are relative to this .iss file.
#define SourceExe        "..\target\release\material-cut.exe"
#define SourceIcon       "..\assets\app.ico"
#define SourceReadme     "..\README.md"
#define OutputFolder     "..\dist"

#if !FileExists(SourceExe)
  #error Release binary not found. Run "cargo build --release" (or build-installer.bat) first.
#endif

[Setup]
; Never change AppId: it is the identity used for upgrades and uninstall.
AppId={{9D564F38-F6F4-482F-852B-05570BE7D417}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppComments={#MyAppDescription}
VersionInfoVersion={#MyVersionInfoVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyVersionInfoVersion}

DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
AllowNoIcons=yes

; Per-user by default (no admin rights required); the wizard offers all-users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

; 64-bit application.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

OutputDir={#OutputFolder}
OutputBaseFilename={#MyAppShortName}-{#MyAppVersion}-Setup
SetupIconFile={#SourceIcon}
UninstallDisplayIcon={app}\app.ico
UninstallDisplayName={#MyAppName} {#MyAppVersion}

Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
WizardSizePercent=110
ShowLanguageDialog=no
CloseApplications=yes
RestartApplications=no
DisableWelcomePage=no
AppMutex=MaterialCutSingleInstance

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceIcon}"; DestDir: "{app}"; DestName: "app.ico"; Flags: ignoreversion
Source: "{#SourceReadme}"; DestDir: "{app}"; DestName: "README.md"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\app.ico"; Comment: "{#MyAppDescription}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\app.ico"; Comment: "{#MyAppDescription}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Nothing outside {app} is created by the app, so only the install folder is removed.
