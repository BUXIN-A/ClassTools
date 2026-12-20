; =============================================================================
; ClassTools.iss - ClassTools 班级工具 安装程序（Inno Setup 6）
;
; 编译步骤：
;   1) 先构建 release：cargo build --release（产物 target\release\ClassTools.exe）
;   2) 再执行打包脚本：scripts\package.ps1（自动查找 ISCC 并编译本脚本）
;      或手动编译：
;        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\ClassTools.iss
;   3) 产物：dist\ClassTools-v3.0.0-win64-Setup.exe
;
; 版本号默认 3.0.0；打包脚本会通过 /DMyAppVersion=x.y.z 覆盖为 Cargo.toml 中的版本，
; 保证安装包与程序版本一致。
;
; 注意：本文件含中文，必须保存为 UTF-8 with BOM，否则 Inno Setup 会按本地代码页解析。
;
; 安装位置与数据：
;   - 默认安装到 {localappdata}\Programs\ClassTools（当前用户，无需管理员权限）；
;   - 程序的 config.json、data\、temp\、log\ 都在安装目录根下自动创建；
;   - 卸载时清理 config.json / config.v2.backup.json / config.invalid.json 与
;     data / temp / log 目录，并删除开机自启项（值名 ClassTools）。
;
; 自动更新约定（与程序内 core::update 一致）：
;   - 便携 zip / 安装目录中 ClassTools.exe 必须位于 {app} 根目录，
;     zip 内不能多包一层文件夹，否则自动更新解压后找不到程序；
;   - 更新覆盖时保留 config.json 与 data\、temp\、log\，因此这些运行数据不会被升级清除。
; =============================================================================

#ifndef MyAppVersion
  #define MyAppVersion "3.0.0"
#endif

#define MyAppName "ClassTools"
#define MyAppExeName "ClassTools.exe"
#define MyAppPublisher "Bu Xin"
#define MyAppURL "https://github.com/BUXIN-A/ClassTools"

[Setup]
; 稳定的 AppId：升级安装沿用同一卸载记录（与旧版 Countdown 区分，互不覆盖）
AppId={{8C4F2A61-7B3D-4E58-A2C9-1F6D5E8B3A47}
AppName={#MyAppName}
AppVerName={#MyAppName} {#MyAppVersion}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}/releases
VersionInfoVersion={#MyAppVersion}
VersionInfoDescription={#MyAppName} 安装程序
DefaultDirName={localappdata}\Programs\ClassTools
DefaultGroupName=ClassTools
DisableProgramGroupPage=yes
; 当前用户安装，无需管理员权限
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=ClassTools-v{#MyAppVersion}-win64-Setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
LicenseFile=..\LICENSE
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; 检测正在运行的实例（与程序内互斥体同名）；安装/卸载时提示先关闭程序
AppMutex=Local\ClassTools_SingleInstance_Mutex
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: checkedonce

[Files]
; 程序与说明文件都放在 {app} 根目录，便于 zip 自动更新按同名覆盖
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\ClassTools"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,ClassTools}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\ClassTools"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,ClassTools}"; Flags: nowait postinstall skipifsilent

[Registry]
; 开机自启项由程序自身维护（HKCU Run 值名 ClassTools），安装程序不写入也不清空该值，
; 只登记“卸载时删除”，避免覆盖用户当前的自启选择。
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "ClassTools"; Flags: dontcreatekey uninsdeletevalue

[UninstallDelete]
; 卸载时清理运行数据：配置、旧版/损坏配置备份、数据、临时文件与日志
Type: files; Name: "{app}\config.json"
Type: files; Name: "{app}\config.v2.backup.json"
Type: files; Name: "{app}\config.invalid.json"
Type: filesandordirs; Name: "{app}\data"
Type: filesandordirs; Name: "{app}\temp"
Type: filesandordirs; Name: "{app}\log"
