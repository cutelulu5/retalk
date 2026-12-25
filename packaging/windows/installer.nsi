Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "Win\COM.nsh"

!define NAME "ReTalk"
!define LAUNCHER "$SMPROGRAMS\ReTalk.lnk"
!define APPKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ReTalk"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
Name "${NAME} ${VERSION}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\ReTalk"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails nevershow
ShowUninstDetails nevershow
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "ReTalk Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "ReTalk contributors"

!define MUI_ICON "../../assets/icons/retalk.ico"
!define MUI_UNICON "../../assets/icons/retalk.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "安装 ReTalk"
!define MUI_WELCOMEPAGE_TEXT "将为当前用户安装 ReTalk 和本地中文识别模型。$\r$\n$\r$\n按 Alt+R 查看回复建议，按 Tab 填入。发送前仍可编辑。$\r$\n$\r$\n安装或升级前，请先从任务栏通知区域退出 ReTalk。"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\ReTalk.exe"
!define MUI_FINISHPAGE_RUN_TEXT "启动 ReTalk"
!define MUI_FINISHPAGE_LINK "如自检提示缺少运行库，下载微软 Visual C++ x64 运行库"
!define MUI_FINISHPAGE_LINK_LOCATION "https://aka.ms/vs/17/release/vc_redist.x64.exe"
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "卸载 ReTalk 将移除程序文件和快捷方式。你的配置、凭据与本地联系人数据会保留。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!macro RequireStopped
    FindWindow $0 "ReTalk.Desktop.Notify"
    ${If} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "ReTalk 仍在运行，请从任务栏通知区域退出后再试。" /SD IDOK
        SetErrorLevel 3
        Quit
    ${EndIf}
!macroend

; A user may have replaced a shortcut, especially the old desktop icon.
; Read the existing link without launching or resolving its target.
!macro RemoveShortcut LINK TARGET ARGS
    ${If} ${FileExists} "${LINK}"
        !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
        ${If} $0 P<> 0
            ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
            ${If} $1 P<> 0
                ${IPersistFile::Load} $1 '("${LINK}",${STGM_READ}).r2'
                ${IUnknown::Release} $1 ""
                ${If} $2 = 0
                    ${IShellLink::GetPath} $0 '(.r3,${NSIS_MAX_STRLEN},0,0).r2'
                    ${IShellLink::GetArguments} $0 '(.r4,${NSIS_MAX_STRLEN}).r5'
                    ${If} $2 = 0
                    ${AndIf} $3 == "${TARGET}"
                    ${AndIf} $5 = 0
                    ${AndIf} $4 == "${ARGS}"
                        Delete "${LINK}"
                    ${EndIf}
                ${EndIf}
            ${EndIf}
            ${IUnknown::Release} $0 ""
        ${EndIf}
    ${EndIf}
!macroend

Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastWin10}
        MessageBox MB_OK|MB_ICONSTOP "ReTalk 需要 64 位 Windows 10 或更新版本。" /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}
    !insertmacro RequireStopped
    SetRegView 64
FunctionEnd

Function un.onInit
    !insertmacro RequireStopped
    SetRegView 64
FunctionEnd

Section
    !insertmacro RequireStopped
    SetShellVarContext current
    SetOutPath "$INSTDIR"
    File /r "${STAGE}\*"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    CreateShortCut "${LAUNCHER}" "$INSTDIR\ReTalk.exe"
    ; v0.2.0 also registered settings and diagnostics as separate apps.
    ReadRegStr $0 HKCU "${APPKEY}" "InstallLocation"
    ${If} $0 == "$INSTDIR"
        !insertmacro RemoveShortcut "$SMPROGRAMS\ReTalk\ReTalk.lnk" "$INSTDIR\ReTalk.exe" ""
        !insertmacro RemoveShortcut "$SMPROGRAMS\ReTalk\ReTalk 设置.lnk" "$INSTDIR\ReTalk.exe" "--settings"
        !insertmacro RemoveShortcut "$SMPROGRAMS\ReTalk\ReTalk 自检.lnk" "$INSTDIR\check.cmd" ""
        !insertmacro RemoveShortcut "$DESKTOP\ReTalk.lnk" "$INSTDIR\ReTalk.exe" ""
        RMDir "$SMPROGRAMS\ReTalk"
    ${EndIf}
    WriteRegStr HKCU "${APPKEY}" "DisplayName" "${NAME}"
    WriteRegStr HKCU "${APPKEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${APPKEY}" "Publisher" "ReTalk"
    WriteRegStr HKCU "${APPKEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${APPKEY}" "DisplayIcon" "$INSTDIR\ReTalk.exe"
    WriteRegStr HKCU "${APPKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${APPKEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${APPKEY}" "EstimatedSize" ${SIZE_KB}
    WriteRegDWORD HKCU "${APPKEY}" "NoModify" 1
    WriteRegDWORD HKCU "${APPKEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
    !insertmacro RequireStopped
    SetShellVarContext current
    ReadRegStr $0 HKCU "${RUNKEY}" "ReTalk"
    ${If} $0 == '"$INSTDIR\ReTalk.exe"'
        DeleteRegValue HKCU "${RUNKEY}" "ReTalk"
    ${EndIf}
    DeleteRegKey HKCU "${APPKEY}"
    !insertmacro RemoveShortcut "${LAUNCHER}" "$INSTDIR\ReTalk.exe" ""
    ; Generated from the exact files in the package. Never recurse into
    ; arbitrary subdirectories or touch settings, credentials or databases.
    !include "${UNINSTALL_FILES}"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
SectionEnd
