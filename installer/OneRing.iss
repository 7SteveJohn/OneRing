; OneRing 安装脚本（Inno Setup 6）
;
; 前置步骤：
;   cargo build --offline --release
; 编译安装器：
;   "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" installer\OneRing.iss
; 产物：installer\OneRing-Setup-0.2.0.exe

#define MyAppName "OneRing"
#define MyAppVersion "0.2.0"
#define MyAppExeName "OneRing.exe"

[Setup]
AppId={{9A6C4F21-8E3B-4D72-B514-3C7F2A8D6E19}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=OneRing
DefaultDirName={autopf}\OneRing
DefaultGroupName=OneRing
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=.
OutputBaseFilename=OneRing-Setup-{#MyAppVersion}
PrivilegesRequired=lowest

[Languages]
Name: "chinesesimp"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "启动 OneRing"; Flags: nowait postinstall; Check: ShouldLaunchAfterInstall

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM OneRing.exe"; Flags: runhidden; RunOnceId: "KillOneRing"

[Code]
var
  DataDirPage: TInputDirWizardPage;
  SearchOptionPage: TInputOptionWizardPage;
  SearchRootPage: TInputDirWizardPage;
  HadPointer: Boolean;
  HasExistingConfig: Boolean;

function PointerFile: String;
begin
  Result := ExpandConstant('{userappdata}\OneRing\datadir.txt');
end;

function DefaultDataDir: String;
begin
  Result := ExpandConstant('{userappdata}\OneRing');
end;

function StripTrailing(const S: String): String;
begin
  Result := S;
  while (Length(Result) > 3) and (Copy(Result, Length(Result), 1) = '\') do
    Result := Copy(Result, 1, Length(Result) - 1);
end;

function ExistingDataDir: String;
var
  Raw: AnsiString;
  S: String;
begin
  Result := '';
  if not HadPointer then Exit;
  if LoadStringFromFile(PointerFile, Raw) then begin
    S := Trim(string(Raw));
    if (S <> '') and DirExists(S) then
      Result := S;
  end;
end;

procedure InitializeWizard;
var
  Existing: String;
begin
  HadPointer := FileExists(PointerFile);

  DataDirPage := CreateInputDirPage(wpSelectDir,
    '数据与索引库位置', '配置与独立检索索引存放在哪里？',
    'OneRing 默认将配置与独立检索快照（quick_index.bin）存放在下方目录。'
    + #13#10 + '如果不想放在 C 盘，可以在此直接选择其他盘符目录。'
    + #13#10 + '安装完成后仍可在「设置 -> 数据源与扩展」中随时修改索引库存储目录。',
    False, DefaultDataDir);
  DataDirPage.Add('数据目录：');
  if HadPointer then begin
    DataDirPage.Description :=
      '检测到已有数据目录（已自动预填）。直接点击「下一步」保持不变，'
      + #13#10 + '只有修改为新路径时，安装器才会更新重定向位置。';
    Existing := ExistingDataDir;
    if Existing <> '' then
      DataDirPage.Values[0] := Existing
    else
      DataDirPage.Values[0] := DefaultDataDir;
  end else
    DataDirPage.Values[0] := DefaultDataDir;

  Existing := ExistingDataDir;
  if Existing = '' then Existing := DefaultDataDir;
  HasExistingConfig := FileExists(Existing + '\config.json');

  SearchOptionPage := CreateInputOptionPage(DataDirPage.ID,
    '文件检索范围（独立极速模式）', '选择独立极速检索默认扫描哪些目录',
    '若本机未安装 FileButler，OneRing 将使用内置独立极速检索（无需管理员权限）。'
    + #13#10 + '你可以选择是否扫描系统默认用户目录（位于 C 盘），装完后也可在设置中随时调整。',
    False, False);
  SearchOptionPage.Add('包含系统默认目录（桌面、下载、文档、开始菜单）');
  if HasExistingConfig then begin
    SearchOptionPage.Add('覆盖现有检索目录设置（取消勾选则保留当前配置）');
    SearchOptionPage.Values[0] := True;
    SearchOptionPage.Values[1] := False;
  end else begin
    SearchOptionPage.Values[0] := True;
  end;

  SearchRootPage := CreateInputDirPage(SearchOptionPage.ID,
    '自定义检索目录（可选）', '指定额外或替代的文件检索根目录',
    '如果取消了系统默认目录，或希望直接检索其他盘的工作目录，请在此选择。'
    + #13#10 + '留空可直接点击「下一步」跳过，后续随时可在设置页添加或清空。',
    False, '');
  SearchRootPage.Add('自定义检索目录（可选）：');
  SearchRootPage.Values[0] := '';
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if (PageID = SearchRootPage.ID) and HasExistingConfig and (not SearchOptionPage.Values[1]) then
    Result := True;
end;

function EffectiveDataDir: String;
var
  Param, Chosen, Effective: String;
begin
  Result := '';
  Param := ExpandConstant('{param:datadir|}');
  if WizardSilent then begin
    if Param <> '' then Result := Param;
    Exit;
  end;
  Chosen := DataDirPage.Values[0];
  if Param <> '' then Chosen := Param;
  Effective := ExistingDataDir;
  if Effective = '' then
    Effective := DefaultDataDir;
  if CompareText(StripTrailing(Chosen), StripTrailing(Effective)) = 0 then Exit;
  Result := Chosen;
end;

function ShouldLaunchAfterInstall: Boolean;
begin
  if not WizardSilent then
    Result := True
  else
    Result := ExpandConstant('{param:launchafter|0}') = '1';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  Target, IncFlag, ExtraDir, SearchArgs: String;
begin
  if CurStep <> ssPostInstall then Exit;

  Target := EffectiveDataDir;
  if Target <> '' then begin
    if not Exec(ExpandConstant('{app}\{#MyAppExeName}'),
      '--set-data-dir "' + Target + '"', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode) or (ResultCode <> 0) then begin
      MsgBox('已安装 OneRing，但数据目录 ' + Target + ' 不可用（无法创建或无写入权限）。'
        + #13#10 + '程序将回退使用默认数据目录，可在设置中重新指定。',
        mbInformation, MB_OK);
    end;
  end;

  if (not WizardSilent) and ((not HasExistingConfig) or SearchOptionPage.Values[1]) then begin
    if SearchOptionPage.Values[0] then
      IncFlag := '1'
    else
      IncFlag := '0';
    SearchArgs := '--set-install-search --include-default=' + IncFlag;
    ExtraDir := Trim(SearchRootPage.Values[0]);
    if ExtraDir <> '' then
      SearchArgs := SearchArgs + ' --extra-root="' + ExtraDir + '"';
    Exec(ExpandConstant('{app}\{#MyAppExeName}'), SearchArgs, '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode);
  end;
end;
