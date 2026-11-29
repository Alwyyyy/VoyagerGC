#ifndef AppVersion
  #define AppVersion "0.3.0"
#endif

[Setup]
AppId={{8D6B4F9A-3E1E-4D6D-9B2D-7C8A9F201B44}
AppName=Voyager GC
AppVersion={#AppVersion}
AppPublisher=Alwyyyy
AppPublisherURL=https://github.com/Alwyyyy/VoyagerGC
AppSupportURL=https://github.com/Alwyyyy/VoyagerGC/issues
AppUpdatesURL=https://github.com/Alwyyyy/VoyagerGC/releases
DefaultDirName={autopf}\Voyager GC
DefaultGroupName=Voyager GC
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=VoyagerGC-Setup-{#AppVersion}-win64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\voyager-gc-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\voyager-gc-client.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Voyager GC Host (Start Server)"; Filename: "{cmd}"; Parameters: "/k """"{app}\voyager-gc-host.exe"" serve --wan"""; WorkingDir: "{app}"
Name: "{group}\Voyager GC Host (Scan Games & Drivers)"; Filename: "{cmd}"; Parameters: "/k """"{app}\voyager-gc-host.exe"" scan --wan"""; WorkingDir: "{app}"
Name: "{group}\Voyager GC (Restore Displays)"; Filename: "{app}\voyager-gc-host.exe"; Parameters: "restore-displays"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallProgram,Voyager GC}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Voyager GC Host"; Filename: "{cmd}"; Parameters: "/k """"{app}\voyager-gc-host.exe"" serve --wan"""; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{cmd}"; Parameters: "/k """"{app}\voyager-gc-host.exe"" scan --wan"""; WorkingDir: "{app}"; Description: "Run Voyager GC Host audit (GPU, drivers, Steam library)"; Flags: nowait postinstall skipifsilent
