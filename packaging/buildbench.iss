; BuildBench Inno Setup script -> produces BuildBench-Setup.exe
; Build first:  cargo build --release --features gui --target x86_64-pc-windows-msvc
#define MyAppName "BuildBench"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "ProTechSean"
#define MyAppExeName "buildbench.exe"

[Setup]
AppId={{8F3C1A2E-7B4D-4E5A-9C6B-2D1F0A8E5B3C}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\BuildBench
DefaultGroupName=BuildBench
DisableProgramGroupPage=yes
OutputBaseFilename=BuildBench-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop icon"; GroupDescription: "Additional icons:"

[Files]
Source: "..\target\x86_64-pc-windows-msvc\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\BuildBench"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\BuildBench CLI"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--help"
Name: "{autodesktop}\BuildBench"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "gui"; Description: "Launch BuildBench"; Flags: nowait postinstall skipifsilent
