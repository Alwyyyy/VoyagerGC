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
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\voyager-gc-host.exe
OutputDir=..\dist
OutputBaseFilename=VoyagerGC-Setup-{#AppVersion}-win64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline dialog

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
Name: "{group}\Voyager GC"; Filename: "{app}\voyager-gc-host.exe"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallProgram,Voyager GC}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Voyager GC"; Filename: "{app}\voyager-gc-host.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "netsh"; Parameters: "advfirewall firewall delete rule name=""Voyager GC Host (UDP 48900)"""; Flags: runhidden; StatusMsg: "Configuring Windows Firewall..."
Filename: "netsh"; Parameters: "advfirewall firewall add rule name=""Voyager GC Host (UDP 48900)"" dir=in action=allow protocol=UDP localport=48900-48901 program=""{app}\voyager-gc-host.exe"" enable=yes"; Flags: runhidden; StatusMsg: "Allowing Voyager GC Host UDP ports in Windows Firewall..."
Filename: "{app}\voyager-gc-host.exe"; WorkingDir: "{app}"; Description: "Launch Voyager GC and open Web Dashboard"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "netsh"; Parameters: "advfirewall firewall delete rule name=""Voyager GC Host (UDP 48900)"""; Flags: runhidden; RunOnceId: "RemoveVoyagerFirewallRule"
