[Setup]
; Keep this ID for all releases so upgrades reuse the same installation.
AppId={{95FF1B65-E787-448B-A413-ED1DB60CA917}
AppName=KskVoiceType
AppVersion={#AppVersion}
AppMutex=Local\KskVoiceType
CloseApplications=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19045
DefaultDirName={localappdata}\Programs\KskVoiceType
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\kskvoicetype.exe
VersionInfoVersion={#NumericVersion}
VersionInfoTextVersion={#AppVersion}
SetupIconFile=..\app\assets\microphone.ico
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir={#ArtifactDir}
OutputBaseFilename=KskVoiceType-{#AppVersion}-Setup-Win10-11-x64

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Messages]
english.SetupAppRunningError=KskVoiceType is running. Right-click its microphone icon in the notification area and choose Exit. Then click OK to continue, or Cancel to quit Setup.
russian.SetupAppRunningError=KskVoiceType запущен. Щёлкни правой кнопкой по значку микрофона в области уведомлений и выбери «Выход». Затем нажми «ОК» для продолжения или «Отмена» для выхода из установщика.
english.UninstallAppRunningError=KskVoiceType is running. Right-click its microphone icon in the notification area and choose Exit. Then click OK to continue, or Cancel to quit.
russian.UninstallAppRunningError=KskVoiceType запущен. Щёлкни правой кнопкой по значку микрофона в области уведомлений и выбери «Выход». Затем нажми «ОК» для продолжения или «Отмена» для выхода.

[Files]
Source: "{#PayloadDir}\kskvoicetype.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\models\en-ru-uk.tzf"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "{#PayloadDir}\models\silero_vad.onnx"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "{#PayloadDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#PayloadDir}\KskVoiceType-sources.tar.gz"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\KskVoiceType"; Filename: "{app}\kskvoicetype.exe"; WorkingDir: "{app}"
Name: "{userstartup}\KskVoiceType"; Filename: "{app}\kskvoicetype.exe"; WorkingDir: "{app}"
