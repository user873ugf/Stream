; Instalador do Stream para Windows (Inno Setup 6), sem assinatura digital.
; O CI compila com: iscc /DVersao=0.1.0 /DExecutavel=caminho\stream.exe /DSaida=pasta stream.iss
; Instala só para quem está usando o PC (sem pedir administrador), em %LOCALAPPDATA%\Programs\Stream.

#ifndef Versao
  #define Versao "0.0.0"
#endif
#ifndef Executavel
  #define Executavel "..\..\target\release\stream.exe"
#endif
#ifndef Saida
  #define Saida "."
#endif

[Setup]
AppId={{7C1E9E52-4B7A-4E8B-9C55-5D3A2F6B1A10}
AppName=Stream
AppVersion={#Versao}
AppVerName=Stream {#Versao}
DefaultDirName={autopf}\Stream
DefaultGroupName=Stream
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.18362
OutputDir={#Saida}
OutputBaseFilename=Stream-{#Versao}-instalador
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\..\crates\stream-app\icones\stream.ico
UninstallDisplayIcon={app}\stream.exe
CloseApplications=yes

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "atalho"; Description: "Criar atalho na área de trabalho"; Flags: unchecked

[Files]
Source: "{#Executavel}"; DestDir: "{app}"; DestName: "stream.exe"; Flags: ignoreversion

[Icons]
Name: "{group}\Stream"; Filename: "{app}\stream.exe"
Name: "{autodesktop}\Stream"; Filename: "{app}\stream.exe"; Tasks: atalho

[Run]
Filename: "{app}\stream.exe"; Description: "Abrir o Stream"; Flags: nowait postinstall skipifsilent
