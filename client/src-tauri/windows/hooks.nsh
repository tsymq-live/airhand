; Airhand Plus 安装包的附加步骤：Tauri NSIS 模板的钩子（tauri.conf.json → bundle.windows.nsis.installerHooks）。
;
; 安装方式（tauri.conf.json 的 installMode 为 perMachine）：
; * 统一以管理员身份（RequestExecutionLevel admin）为所有用户安装到 Program Files，并安装/更新：
;   1. Airhand Plus 系统服务（--install，SYSTEM 权限，支持锁屏、登录界面与 UAC 界面控制；仅在开机自动启动开启时立即启动）；
;   2. 虚拟显示器驱动 MttVDD（--install-vdd，SignPath 签名，x64 系统默认安装）；
;   3. 虚拟 USB 设备驱动 usbip-win2（--install-usbip，微软 WHCP 签名，Win10 1903+ x64 默认安装）。
; * 交互安装采用默认一键流程：不在安装前弹出确认对话框（不显示欢迎页、安装目录页和驱动询问弹窗），
;   直接按默认配置完成安装并自动跳转到完成页，展示各项组件及驱动的实际安装结果；
; * 支持命令行参数：
;   /P        被动安装（无安装进度之外的交互页并自动关闭；若本机已有旧版安装，则自动转为 /S /UPDATE 静默升级；若未曾安装 MttVDD 则不触发签名弹窗）
;   /S        静默安装（应用内自动更新默认使用 /S /UPDATE，全程无 NSIS 界面）
;   /VDD      即使在 /P 或 /S 模式下也强制尝试安装 MttVDD
;   /NOVDD    跳过 MttVDD 安装或更新
;   /NOUSBIP  跳过 usbip-win2 安装或更新
;
; 升级时保留 config.toml（control code、服务器配置、设备列表等）：
; * 覆盖升级或在同版本重装时（PageReinstall 触发旧版本 uninstall.exe /P），安装程序通过环境变量
;   AIRHAND_PLUS_UPGRADE=1 让旧版卸载程序保留 config.toml；开始复制文件（PREINSTALL）时立即清除，
;   防止之后启动的 Airhand Plus 进程继承。
;
; 注意：本文件在 Tauri 模板插入语言与大部分页面之前引入：
; * LangString 直接写语言 ID（2052 简体中文、1033 英语，与 tauri.conf.json 的 languages 对应）；
; * 不能使用 !define MUI_PAGE_CUSTOMFUNCTION_* 期望绑定到结束页（会绑到最前的欢迎页），
;   需通过 MUI_FINISHPAGE_TITLE / MUI_FINISHPAGE_TEXT 变量在运行期注入结束页文案。

!define AIRHAND_UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Airhand Plus"
!define AIRHAND_RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define AIRHAND_STARTUPKEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define AIRHAND_VDDKEY "Software\AirhandPlus\VirtualDisplay"
!define AIRHAND_USBIPKEY "Software\AirhandPlus\Usbip"
!define AIRHAND_LEGACY_USBIPKEY "Software\Airhand\Usbip"
!define AIRHAND_USBIP_UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\{199505b0-b93d-4521-a8c7-897818e0205a}_is1"

!include nsDialogs.nsh
!include WinVer.nsh

; 1：当前具备管理员权限
Var AirhandAdmin
; "AllUsers"（HKLM 已装有历史安装）或 ""
Var AirhandExisting
; 1：升级前本会话里开着托盘，安装完成后重新拉起
Var AirhandRelaunch
; 1：命令行显式传入了 /P（保持全自动关闭、不展示结束页；已有安装时在 GuiInit 转发为静默更新）
Var AirhandCmdPassive
; 1：由默认交互流程内部拉起的免确认子进程（仍需在结束页展示安装结果）
Var AirhandInteractive
; 1：至少有一个核心或默认驱动组件安装失败
Var AirhandHasFailure
; 完成页各组件结果文案与摘要
Var AirhandServiceStatus
Var AirhandVddStatus
Var AirhandUsbipStatus
Var AirhandFinishTitle
Var AirhandInstallSummary

; 结束页标题与摘要绑定到动态变量，在 Finish 页展示时读取 NSIS_HOOK_POSTINSTALL 的实际结果
!define MUI_FINISHPAGE_TITLE "$AirhandFinishTitle"
!define MUI_FINISHPAGE_TEXT "$AirhandInstallSummary"
!define MUI_FINISHPAGE_TEXT_LARGE

; 语言文案（2052 简体中文、1033 英语）
LangString AirhandDirTop 2052 "Airhand Plus 作为系统服务运行，只能安装在 Program Files 目录内。"
LangString AirhandDirTop 1033 "Airhand Plus runs as a system service and must be installed inside Program Files."
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(AirhandDirTop)"

LangString AirhandNoAdmin 2052 "安装 Airhand Plus（包含系统服务与虚拟设备驱动）需要管理员权限，安装程序将退出。"
LangString AirhandNoAdmin 1033 "Installing Airhand Plus (system service and virtual device drivers) requires administrator rights. Setup will exit."
LangString AirhandUninstallNeedsAdmin 2052 "卸载 Airhand Plus 需要管理员权限。"
LangString AirhandUninstallNeedsAdmin 1033 "Uninstalling Airhand Plus requires administrator rights."
LangString AirhandBadInstDir 2052 "Airhand Plus 必须安装在 Program Files 目录内（当前路径：$INSTDIR）。"
LangString AirhandBadInstDir 1033 "Airhand Plus must be installed inside Program Files (selected path: $INSTDIR)."

LangString AirhandFinishTitleOk 2052 "Airhand Plus 安装完成"
LangString AirhandFinishTitleOk 1033 "Airhand Plus is installed"
LangString AirhandFinishTitleWarn 2052 "Airhand Plus 安装完成（部分组件失败）"
LangString AirhandFinishTitleWarn 1033 "Installed with some issues"

LangString AirhandSummaryService 2052 "• 系统服务："
LangString AirhandSummaryService 1033 "• System service: "
LangString AirhandSummaryVdd 2052 "• 虚拟显示器："
LangString AirhandSummaryVdd 1033 "• Virtual display: "
LangString AirhandSummaryUsbip 2052 "• USB/IP 驱动："
LangString AirhandSummaryUsbip 1033 "• USB/IP driver: "
LangString AirhandSummaryDir 2052 "安装目录："
LangString AirhandSummaryDir 1033 "Install folder: "

LangString AirhandStatusServiceOk 2052 "已安装并运行"
LangString AirhandStatusServiceOk 1033 "Installed and running"
LangString AirhandStatusInstalled 2052 "已安装"
LangString AirhandStatusInstalled 1033 "Installed"
LangString AirhandStatusUpdated 2052 "已更新"
LangString AirhandStatusUpdated 1033 "Updated"
LangString AirhandStatusDeclined 2052 "未安装（用户取消或未受信任）"
LangString AirhandStatusDeclined 1033 "Not installed (declined)"
LangString AirhandStatusForeignVdd 2052 "未安装（已存在其他虚拟显示驱动）"
LangString AirhandStatusForeignVdd 1033 "Skipped (other VDD exists)"
LangString AirhandStatusExistingUsbip 2052 "已存在（沿用现有驱动）"
LangString AirhandStatusExistingUsbip 1033 "Already installed (kept)"
LangString AirhandStatusSkipped 2052 "已跳过"
LangString AirhandStatusSkipped 1033 "Skipped"
LangString AirhandStatusUnsupportedArch 2052 "未安装（仅支持 x64 系统）"
LangString AirhandStatusUnsupportedArch 1033 "Unsupported (x64 only)"
LangString AirhandStatusUnsupportedUsbip 2052 "未安装（需 Windows 10 1903+ x64）"
LangString AirhandStatusUnsupportedUsbip 1033 "Needs Win10 1903+ x64"
LangString AirhandStatusFailCode 2052 "安装失败（代码 $0）"
LangString AirhandStatusFailCode 1033 "Failed (code $0)"

; 卸载页文案（勾选同时卸载的虚拟设备驱动）
LangString AirhandVddPageTitle 2052 "虚拟显示器驱动"
LangString AirhandVddPageTitle 1033 "Virtual display driver"
LangString AirhandVddPageSubtitle 2052 "选择是否一起删除"
LangString AirhandVddPageSubtitle 1033 "Choose whether to remove it too"
LangString AirhandVddPageText 2052 "安装 Airhand Plus 时装了虚拟显示器驱动（Virtual Display Driver），显示器关了电源时的远程控制和物理屏幕隔离用的就是它。$\r$\n$\r$\n它平时停用着，不显示任何东西。留着的话，以后重新安装 Airhand Plus 时不用再装；也可以之后在设备管理器的$\"显示适配器$\"里卸载它。"
LangString AirhandVddPageText 1033 "The virtual display driver (Virtual Display Driver) was installed with Airhand Plus: remote control while the monitor is off and physical display isolation use it.$\r$\n$\r$\nIt stays disabled and shows nothing. If you keep it, reinstalling Airhand Plus later won't need to install it again; you can also uninstall it later under $\"Display adapters$\" in Device Manager."
LangString AirhandVddRemove 2052 "同时删除虚拟显示器驱动"
LangString AirhandVddRemove 1033 "Also remove the virtual display driver"
LangString AirhandUsbipRemove 2052 "同时删除虚拟 USB 设备驱动（usbip-win2）"
LangString AirhandUsbipRemove 1033 "Also remove the virtual USB device driver (usbip-win2)"
LangString AirhandDriversPageTitle 2052 "虚拟设备驱动"
LangString AirhandDriversPageTitle 1033 "Virtual device drivers"
LangString AirhandDriversPageText 2052 "安装 Airhand Plus 时一并安装了下列虚拟设备驱动。保留它们的话，以后重新安装 Airhand Plus 时无需重新安装驱动；如果不再需要，可以在下面勾选一并卸载。"
LangString AirhandDriversPageText 1033 "The following virtual device drivers were installed with Airhand Plus. Keeping them avoids reinstalling drivers if you install Airhand Plus again; check any you want to remove now."

; ───────────────────────────── 公共工具宏与函数 ─────────────────────────────

!macro AIRHAND_RESTORE_REGVIEW
  ${If} ${RunningX64}
    SetRegView 64
  ${Else}
    SetRegView 32
  ${EndIf}
!macroend

!macro AIRHAND_CHECK_ADMIN UN
Function ${UN}AirhandCheckAdmin
  Push $0
  UserInfo::GetAccountType
  Pop $0
  StrCpy $AirhandAdmin 0
  ${If} $0 == "Admin"
  ${OrIf} $0 == "Power"
    StrCpy $AirhandAdmin 1
  ${EndIf}
  Pop $0
FunctionEnd
!macroend
!insertmacro AIRHAND_CHECK_ADMIN ""
!insertmacro AIRHAND_CHECK_ADMIN "un."

; ───────────────────────────── 安装程序 ─────────────────────────────

!define MUI_CUSTOMFUNCTION_GUIINIT AirhandGuiInit
Function AirhandGuiInit
  System::Call 'kernel32::SetEnvironmentVariableW(w "AIRHAND_PLUS_UPGRADE", w "1")'
  Push $0
  Push $1
  StrCpy $AirhandInteractive 0
  ClearErrors
  ${GetOptions} $CMDLINE "/AIRHAND_INTERACTIVE" $0
  ${IfNot} ${Errors}
    StrCpy $AirhandInteractive 1
  ${EndIf}

  StrCpy $AirhandCmdPassive 0
  ${If} $AirhandInteractive != 1
    ClearErrors
    ${GetOptions} $CMDLINE "/P" $0
    ${IfNot} ${Errors}
      StrCpy $AirhandCmdPassive 1
    ${EndIf}
  ${EndIf}

  Call AirhandCheckAdmin
  ${If} $AirhandAdmin != 1
    ${IfNot} ${Silent}
    ${AndIf} $AirhandCmdPassive != 1
      MessageBox MB_ICONSTOP "$(AirhandNoAdmin)"
    ${EndIf}
    Pop $1
    Pop $0
    SetErrorLevel 740 ; ERROR_ELEVATION_REQUIRED
    Quit
  ${EndIf}

  Call AirhandDetectExisting

  ; 旧版客户端应用内更新会传入 /P：已有安装时转发为静默更新，避免升级到新版时仍弹出 NSIS 界面
  ${If} $AirhandCmdPassive == 1
  ${AndIf} $AirhandExisting != ""
  ${AndIf} $AirhandInteractive != 1
  ${AndIfNot} ${Silent}
    System::Call 'kernel32::SetEnvironmentVariableW(w "AIRHAND_PLUS_UPGRADE", p 0)'
    ${GetParameters} $0
    HideWindow
    ClearErrors
    ExecWait '"$EXEPATH" /S /UPDATE $0' $1
    ${IfNot} ${Errors}
      SetErrorLevel $1
      Pop $1
      Pop $0
      Quit
    ${EndIf}
    System::Call 'kernel32::SetEnvironmentVariableW(w "AIRHAND_PLUS_UPGRADE", w "1")'
    ShowWindow $HWNDPARENT ${SW_SHOW}
  ${EndIf}

  ; 默认交互安装不弹出欢迎页/路径页/覆盖提示页：在已提权进程内带着 /P 与内部标记直接进入安装，最后展示结果页
  ${If} $AirhandInteractive != 1
  ${AndIf} $AirhandCmdPassive != 1
  ${AndIfNot} ${Silent}
    ${GetParameters} $0
    HideWindow
    ClearErrors
    ExecWait '"$EXEPATH" /P /AIRHAND_INTERACTIVE $0' $1
    ${IfNot} ${Errors}
      SetErrorLevel $1
      Pop $1
      Pop $0
      Quit
    ${EndIf}
    ShowWindow $HWNDPARENT ${SW_SHOW}
  ${EndIf}

  Call AirhandCheckRunning
  Pop $1
  Pop $0
FunctionEnd

Function AirhandDetectExisting
  Push $0
  StrCpy $AirhandExisting ""
  !insertmacro AIRHAND_RESTORE_REGVIEW
  ReadRegStr $0 HKLM "${AIRHAND_UNINSTKEY}" "UninstallString"
  ${If} $0 != ""
    StrCpy $AirhandExisting "AllUsers"
  ${EndIf}
  Pop $0
FunctionEnd

; $INSTDIR 在 DIR 里面（不是 DIR 本身）的话 RESULT 为 1，否则为 0（不分大小写）
!macro AIRHAND_UNDER RESULT DIR
  Push $R0
  Push $R1
  StrLen $R0 "${DIR}\"
  StrCpy $R1 $INSTDIR $R0
  StrCpy ${RESULT} 0
  ${IfThen} $R1 == "${DIR}\" ${|} StrCpy ${RESULT} 1 ${|}
  Pop $R1
  Pop $R0
!macroend

; perMachine 安装只能在 Program Files 内，避免系统服务运行在普通用户可写的路径下
Function AirhandCheckInstDir
  Push $1
  StrCpy $0 0
  !insertmacro AIRHAND_UNDER $1 $PROGRAMFILES64
  ${IfThen} $1 == 1 ${|} StrCpy $0 1 ${|}
  !insertmacro AIRHAND_UNDER $1 $PROGRAMFILES32
  ${IfThen} $1 == 1 ${|} StrCpy $0 1 ${|}
  Pop $1
FunctionEnd

Function .onVerifyInstDir
  Push $0
  Call AirhandCheckInstDir
  ${If} $0 != 1
    Pop $0
    Abort
  ${EndIf}
  Pop $0
FunctionEnd

; 本会话里有没有开着的托盘：它等着命名事件 Local\AirhandPlus.Quit（见 src/winsvc/mod.rs 的 watch_quit）
Function AirhandCheckRunning
  Push $0
  System::Call 'kernel32::OpenEventW(i 0x00100000, i 0, w "Local\AirhandPlus.Quit") p .r0'
  ${If} $0 P<> 0
    StrCpy $AirhandRelaunch 1
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
  Pop $0
FunctionEnd

; 检查系统是否满足且尚未安装 usbip-win2（返回 $0：1 可安装，2 本机已有外部安装，0 系统不支持）
Function AirhandUsbipCheck
  Push $1
  StrCpy $0 0
  ${If} ${IsNativeAMD64}
  ${AndIf} ${AtLeastBuild} 18362
    SetRegView 64
    ReadRegStr $1 HKLM "${AIRHAND_USBIPKEY}" "Instance"
    ${If} $1 == ""
      ReadRegStr $1 HKLM "${AIRHAND_LEGACY_USBIPKEY}" "Instance"
    ${EndIf}
    ${If} $1 == ""
      ReadRegStr $1 HKLM "${AIRHAND_USBIP_UNINSTKEY}" "UninstallString"
    ${EndIf}
    SetRegView 32
    ${If} $1 == ""
      ReadRegStr $1 HKLM "${AIRHAND_USBIP_UNINSTKEY}" "UninstallString"
    ${EndIf}
    !insertmacro AIRHAND_RESTORE_REGVIEW
    ${If} $1 == ""
      StrCpy $0 1
    ${Else}
      StrCpy $0 2
    ${EndIf}
  ${EndIf}
  Pop $1
FunctionEnd

; 在复制文件之前失败：模板已经用 SetOutPath 建好了安装目录，空着的话删掉，然后退出
Function AirhandQuitBeforeInstall
  SetOutPath $TEMP
  RMDir $INSTDIR
  Quit
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  ; 旧版本卸载程序（若有）已执行完毕，立即清理环境标记，防止后续进程继承
  System::Call 'kernel32::SetEnvironmentVariableW(w "AIRHAND_PLUS_UPGRADE", p 0)'
  System::Call 'kernel32::SetEnvironmentVariableW(w "AIRHAND_PLUS_INSTALLER_VERSION", p 0)'

  Call AirhandCheckAdmin
  ${If} $AirhandAdmin != 1
    ${IfNot} ${Silent}
    ${AndIf} $AirhandCmdPassive != 1
      MessageBox MB_ICONSTOP "$(AirhandNoAdmin)"
    ${EndIf}
    SetErrorLevel 740 ; ERROR_ELEVATION_REQUIRED
    Call AirhandQuitBeforeInstall
  ${EndIf}

  Call AirhandCheckInstDir
  ${If} $0 != 1
    ${IfNot} ${Silent}
    ${AndIf} $AirhandCmdPassive != 1
      MessageBox MB_ICONSTOP "$(AirhandBadInstDir)"
    ${EndIf}
    SetErrorLevel 267 ; ERROR_DIRECTORY
    Call AirhandQuitBeforeInstall
  ${EndIf}

  ${If} ${Silent}
    Call AirhandDetectExisting
    SetOutPath $INSTDIR
    Call AirhandCheckRunning
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    DetailPrint "Stopping Airhand Plus…"
    nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --stop'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  StrCpy $AirhandHasFailure 0
  StrCpy $AirhandVddStatus "$(AirhandStatusSkipped)"
  StrCpy $AirhandUsbipStatus "$(AirhandStatusSkipped)"
  StrCpy $AirhandServiceStatus "$(AirhandStatusSkipped)"

  !insertmacro AIRHAND_RESTORE_REGVIEW

  ; 首次安装时删除历史遗留的"任务管理器启动项已禁用"记录，避免开机启动被旧记录拦截
  ${If} $AirhandExisting == ""
    DeleteRegValue HKLM "${AIRHAND_STARTUPKEY}" "AirhandPlus"
  ${EndIf}

  ; ── 1. 虚拟显示器驱动 MttVDD（默认安装/更新，不额外弹确认窗） ──
  ClearErrors
  ${GetOptions} $CMDLINE "/NOVDD" $1
  ${IfNot} ${Errors}
    ReadRegStr $2 HKLM "${AIRHAND_VDDKEY}" "Instance"
    ${If} $2 == ""
      WriteRegStr HKLM "${AIRHAND_VDDKEY}" "InstallOutcome" "skipped"
    ${EndIf}
    StrCpy $AirhandVddStatus "$(AirhandStatusSkipped)"
    DetailPrint "MttVDD virtual display driver skipped (/NOVDD)"
  ${Else}
    ReadRegStr $2 HKLM "${AIRHAND_VDDKEY}" "Instance"
    ${If} $2 != ""
      DetailPrint "Updating MttVDD virtual display driver…"
      ClearErrors
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-vdd' $0
      ${If} ${Errors}
        StrCpy $0 1
      ${EndIf}
      ${If} $0 == 0
        StrCpy $AirhandVddStatus "$(AirhandStatusUpdated)"
        DetailPrint "MttVDD virtual display driver updated"
      ${ElseIf} $0 == 2
        StrCpy $AirhandVddStatus "$(AirhandStatusDeclined)"
        DetailPrint "MttVDD virtual display driver update declined"
      ${ElseIf} $0 == 3
        StrCpy $AirhandVddStatus "$(AirhandStatusForeignVdd)"
        DetailPrint "Another virtual display driver is present; skipping MttVDD"
      ${Else}
        StrCpy $AirhandVddStatus "$(AirhandStatusFailCode)"
        StrCpy $AirhandHasFailure 1
        DetailPrint "MttVDD virtual display driver update failed ($0)"
      ${EndIf}
    ${ElseIf} ${IsNativeAMD64}
      StrCpy $3 0
      ${If} $AirhandCmdPassive != 1
      ${AndIfNot} ${Silent}
        StrCpy $3 1
      ${Else}
        ClearErrors
        ${GetOptions} $CMDLINE "/VDD" $1
        ${IfNot} ${Errors}
          StrCpy $3 1
        ${EndIf}
      ${EndIf}
      ${If} $3 == 1
        DetailPrint "Installing MttVDD virtual display driver…"
        ClearErrors
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-vdd' $0
        ${If} ${Errors}
          StrCpy $0 1
        ${EndIf}
        ${If} $0 == 0
          StrCpy $AirhandVddStatus "$(AirhandStatusInstalled)"
          DetailPrint "MttVDD virtual display driver installed"
        ${ElseIf} $0 == 2
          StrCpy $AirhandVddStatus "$(AirhandStatusDeclined)"
          DetailPrint "MttVDD virtual display driver declined by user/Windows trust prompt"
        ${ElseIf} $0 == 3
          StrCpy $AirhandVddStatus "$(AirhandStatusForeignVdd)"
          DetailPrint "Another virtual display driver is present; skipping MttVDD"
        ${Else}
          StrCpy $AirhandVddStatus "$(AirhandStatusFailCode)"
          StrCpy $AirhandHasFailure 1
          DetailPrint "MttVDD virtual display driver failed ($0)"
        ${EndIf}
      ${Else}
        ClearErrors
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-vdd --reuse-only' $0
        ${If} ${Errors}
          StrCpy $0 1
        ${EndIf}
        ${If} $0 == 0
          StrCpy $AirhandVddStatus "$(AirhandStatusInstalled)"
          DetailPrint "MttVDD virtual display driver installed (reusing existing driver)"
        ${Else}
          StrCpy $AirhandVddStatus "$(AirhandStatusSkipped)"
          DetailPrint "MttVDD virtual display driver skipped in unattended mode"
        ${EndIf}
      ${EndIf}
    ${Else}
      StrCpy $AirhandVddStatus "$(AirhandStatusUnsupportedArch)"
      DetailPrint "MttVDD virtual display driver skipped (x64 only)"
    ${EndIf}
  ${EndIf}

  ; ── 2. 虚拟 USB 设备驱动 usbip-win2（微软签名，默认安装/更新，不额外弹确认窗） ──
  ClearErrors
  ${GetOptions} $CMDLINE "/NOUSBIP" $1
  ${IfNot} ${Errors}
    StrCpy $AirhandUsbipStatus "$(AirhandStatusSkipped)"
    DetailPrint "usbip-win2 kernel driver skipped (/NOUSBIP)"
  ${Else}
    ReadRegStr $2 HKLM "${AIRHAND_USBIPKEY}" "Instance"
    ${If} $2 != ""
      DetailPrint "Updating usbip-win2 kernel driver…"
      ClearErrors
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-usbip' $0
      ${If} ${Errors}
        StrCpy $0 1
      ${EndIf}
      ${If} $0 == 0
        StrCpy $AirhandUsbipStatus "$(AirhandStatusUpdated)"
        DetailPrint "usbip-win2 kernel driver updated"
      ${ElseIf} $0 == 2
        StrCpy $AirhandUsbipStatus "$(AirhandStatusDeclined)"
        DetailPrint "usbip-win2 kernel driver update declined"
      ${ElseIf} $0 == 3
        StrCpy $AirhandUsbipStatus "$(AirhandStatusExistingUsbip)"
        DetailPrint "Existing usbip-win2 installation detected; leaving it untouched"
      ${Else}
        StrCpy $AirhandUsbipStatus "$(AirhandStatusFailCode)"
        StrCpy $AirhandHasFailure 1
        DetailPrint "usbip-win2 kernel driver update failed ($0)"
      ${EndIf}
    ${Else}
      Call AirhandUsbipCheck
      ${If} $0 == 1
        DetailPrint "Installing usbip-win2 minimal kernel driver (virtual USB devices)…"
        ClearErrors
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-usbip' $0
        ${If} ${Errors}
          StrCpy $0 1
        ${EndIf}
        ${If} $0 == 0
          StrCpy $AirhandUsbipStatus "$(AirhandStatusInstalled)"
          DetailPrint "usbip-win2 kernel driver installed"
        ${ElseIf} $0 == 2
          StrCpy $AirhandUsbipStatus "$(AirhandStatusDeclined)"
          DetailPrint "usbip-win2 kernel driver declined"
        ${ElseIf} $0 == 3
          StrCpy $AirhandUsbipStatus "$(AirhandStatusExistingUsbip)"
          DetailPrint "Existing usbip-win2 installation detected; leaving it untouched"
        ${Else}
          StrCpy $AirhandUsbipStatus "$(AirhandStatusFailCode)"
          StrCpy $AirhandHasFailure 1
          DetailPrint "usbip-win2 kernel driver failed ($0)"
        ${EndIf}
      ${ElseIf} $0 == 2
        StrCpy $AirhandUsbipStatus "$(AirhandStatusExistingUsbip)"
        DetailPrint "Existing usbip-win2 installation detected; leaving it untouched"
      ${Else}
        StrCpy $AirhandUsbipStatus "$(AirhandStatusUnsupportedUsbip)"
        DetailPrint "usbip-win2 kernel driver skipped (requires Windows 10 1903+ x64)"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  ; ── 3. 注册并启动 Airhand Plus 系统服务 ──
  DetailPrint "Installing the Airhand Plus system service…"
  nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --install'
  Pop $0
  ${If} $0 == 0
    StrCpy $AirhandServiceStatus "$(AirhandStatusServiceOk)"
    DetailPrint "Airhand Plus system service installed"
  ${Else}
    StrCpy $AirhandServiceStatus "$(AirhandStatusFailCode)"
    StrCpy $AirhandHasFailure 1
    DetailPrint "Airhand Plus system service failed ($0)"
  ${EndIf}

  ; ── 4. 升级前本会话开着托盘时恢复托盘进程（被动/静默自动更新不弹主窗口） ──
  ${If} $AirhandRelaunch == 1
    ${If} $AirhandCmdPassive == 1
    ${OrIf} ${Silent}
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--background"
    ${Else}
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
    ${EndIf}
  ${EndIf}

  ; ── 5. 组装完成页结果摘要；交互安装自动跳过进度页直接停留在结果页 ──
  ${If} $AirhandHasFailure == 1
    StrCpy $AirhandFinishTitle "$(AirhandFinishTitleWarn)"
  ${Else}
    StrCpy $AirhandFinishTitle "$(AirhandFinishTitleOk)"
  ${EndIf}
  StrCpy $AirhandInstallSummary "$(AirhandSummaryService)$AirhandServiceStatus$\r$\n$(AirhandSummaryVdd)$AirhandVddStatus$\r$\n$(AirhandSummaryUsbip)$AirhandUsbipStatus$\r$\n$(AirhandSummaryDir)$INSTDIR"

  ${If} $AirhandCmdPassive != 1
  ${AndIfNot} ${Silent}
    StrCpy $PassiveMode 0
    SetAutoClose true
  ${EndIf}
!macroend

; ───────────────────────────── 卸载程序 ─────────────────────────────

Var AirhandRemoveVdd
Var AirhandVddCheckbox
Var AirhandRemoveUsbip
Var AirhandUsbipCheckbox
UninstPage custom un.AirhandVddPage un.AirhandVddPageLeave

Function un.AirhandVddPage
  StrCpy $AirhandRemoveVdd 0
  StrCpy $AirhandRemoveUsbip 0
  StrCpy $AirhandVddCheckbox 0
  StrCpy $AirhandUsbipCheckbox 0
  ${If} ${Silent}
    Abort
  ${EndIf}
  Push $0
  Push $1
  Push $2
  ; 被动卸载、升级时由安装程序启动的旧版本卸载程序：不问，留着
  ClearErrors
  ${GetOptions} $CMDLINE "/P" $0
  ${IfNot} ${Errors}
    Pop $2
    Pop $1
    Pop $0
    Abort
  ${EndIf}
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $0
  ${IfNot} ${Errors}
    Pop $2
    Pop $1
    Pop $0
    Abort
  ${EndIf}
  ReadEnvStr $0 AIRHAND_PLUS_UPGRADE
  ${If} $0 == "1"
    Pop $2
    Pop $1
    Pop $0
    Abort
  ${EndIf}
  ; 不是 Airhand Plus 装的（或者没装）：跳过此页
  !insertmacro AIRHAND_RESTORE_REGVIEW
  ReadRegStr $0 HKLM "${AIRHAND_VDDKEY}" "Instance"
  ReadRegStr $1 HKLM "${AIRHAND_USBIPKEY}" "Instance"
  ${If} $0 == ""
  ${AndIf} $1 == ""
    Pop $2
    Pop $1
    Pop $0
    Abort
  ${EndIf}
  ${If} $0 != ""
  ${AndIf} $1 == ""
    !insertmacro MUI_HEADER_TEXT "$(AirhandVddPageTitle)" "$(AirhandVddPageSubtitle)"
  ${Else}
    !insertmacro MUI_HEADER_TEXT "$(AirhandDriversPageTitle)" "$(AirhandVddPageSubtitle)"
  ${EndIf}
  nsDialogs::Create 1018
  Pop $2
  ${If} $0 != ""
  ${AndIf} $1 == ""
    ${NSD_CreateLabel} 0 0 100% 60u "$(AirhandVddPageText)"
    Pop $2
    ${NSD_CreateCheckbox} 0 68u 100% 12u "$(AirhandVddRemove)"
    Pop $AirhandVddCheckbox
  ${Else}
    ${NSD_CreateLabel} 0 0 100% 44u "$(AirhandDriversPageText)"
    Pop $2
    ${If} $0 != ""
      ${NSD_CreateCheckbox} 0 52u 100% 12u "$(AirhandVddRemove)"
      Pop $AirhandVddCheckbox
      ${If} $1 != ""
        ${NSD_CreateCheckbox} 0 70u 100% 12u "$(AirhandUsbipRemove)"
        Pop $AirhandUsbipCheckbox
      ${EndIf}
    ${ElseIf} $1 != ""
      ${NSD_CreateCheckbox} 0 52u 100% 12u "$(AirhandUsbipRemove)"
      Pop $AirhandUsbipCheckbox
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.AirhandVddPageLeave
  ${If} $AirhandVddCheckbox P<> 0
    ${NSD_GetState} $AirhandVddCheckbox $AirhandRemoveVdd
  ${EndIf}
  ${If} $AirhandUsbipCheckbox P<> 0
    ${NSD_GetState} $AirhandUsbipCheckbox $AirhandRemoveUsbip
  ${EndIf}
FunctionEnd

!define MUI_CUSTOMFUNCTION_UNGUIINIT un.AirhandGuiInit
Function un.AirhandGuiInit
  Call un.AirhandCheckAdmin
  ${If} $AirhandAdmin != 1
    ${IfNot} ${Silent}
      MessageBox MB_ICONSTOP "$(AirhandUninstallNeedsAdmin)"
    ${EndIf}
    SetErrorLevel 740 ; ERROR_ELEVATION_REQUIRED
    Quit
  ${EndIf}
FunctionEnd

!macro NSIS_HOOK_PREUNINSTALL
  Call un.AirhandCheckAdmin
  ${If} $AirhandAdmin != 1
    SetErrorLevel 740 ; ERROR_ELEVATION_REQUIRED
    Quit
  ${EndIf}
  DetailPrint "Removing Airhand Plus…"
  nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall'
  Pop $0
  ${If} $0 != 0
    ; airhand-plus.exe 运行失败（例如已经损坏）：直接删除注册的服务与开机项
    nsExec::ExecToLog '"$SYSDIR\sc.exe" stop AirhandPlus'
    Pop $0
    Sleep 3000
    nsExec::ExecToLog '"$SYSDIR\sc.exe" delete AirhandPlus'
    Pop $0
    DeleteRegValue HKLM "${AIRHAND_RUNKEY}" "AirhandPlus"
  ${EndIf}
  ; 勾选了一起删除虚拟显示器驱动 / usbip-win2 驱动（un.AirhandVddPage）：服务已经停了，要在删文件之前运行
  ${If} $AirhandRemoveVdd == ${BST_CHECKED}
    DetailPrint "Removing the virtual display driver…"
    nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-vdd'
    Pop $0
  ${EndIf}
  ${If} $AirhandRemoveUsbip == ${BST_CHECKED}
    DetailPrint "Removing the usbip-win2 kernel driver…"
    nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-usbip'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ReadEnvStr $0 AIRHAND_PLUS_UPGRADE
  ${If} $UpdateMode <> 1
  ${AndIf} $0 != "1"
    !insertmacro AIRHAND_RESTORE_REGVIEW
    Delete "$INSTDIR\config.toml"
    Delete "$INSTDIR\config.toml.tmp"
    Delete "$INSTDIR\airhand-privacy.png"
    Delete "$INSTDIR\airhand-privacy.png.tmp"
    RMDir "$INSTDIR"
    DeleteRegKey HKLM "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKLM "${MANUKEY}"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
    DeleteRegValue HKLM "${AIRHAND_STARTUPKEY}" "AirhandPlus"
    ReadRegStr $2 HKLM "${AIRHAND_VDDKEY}" "Instance"
    ${If} $2 == ""
      DeleteRegKey HKLM "${AIRHAND_VDDKEY}"
    ${EndIf}
    ReadRegStr $2 HKLM "${AIRHAND_USBIPKEY}" "Instance"
    ${If} $2 == ""
      DeleteRegKey HKLM "${AIRHAND_USBIPKEY}"
    ${EndIf}
    DeleteRegKey /ifempty HKLM "${MANUKEY}"
    SetShellVarContext current
    RMDir /r "$APPDATA\${BUNDLEID}"
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
    nsExec::ExecToLog '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name=all program="$INSTDIR\${MAINBINARYNAME}.exe"'
    Pop $0
  ${EndIf}
  ; 控制台的 WebView 临时目录（正常退出时已经删除，这里清理强制结束时的残留）
  FindFirst $1 $2 "$TEMP\airhand-plus-webview-*"
  ${DoWhile} $2 != ""
    RMDir /r "$TEMP\$2"
    FindNext $1 $2
  ${Loop}
  FindClose $1
!macroend
