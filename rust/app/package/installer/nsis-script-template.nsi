Unicode True
RequestExecutionLevel user
SetCompressor /SOLID lzma
!include "LogicLib.nsh"
!include "MUI2.nsh"
!include "FileFunc.nsh"


!define APP_PUBLISHER "{{ app_publisher }}"
!define APP_NAME "{{ app_name }}"
!define APP_DISPLAY_NAME "{{ app_display_name }}"
!define APP_DATA_DIR_NAME "{{ app_data_dir_name }}"
!define APP_VERSION "{{ app_version }}"
!define APP_VERSION_WITH_BUILD "{{ app_version_with_build }}"
!define APP_DISPLAY_VERSION "{{ app_display_version }}"
!define SOURCE_CODE_URL "{{ source_code_url }}"
!define PROJECT_WEBSITE "{{ project_website }}"
!define COPYRIGHT "{{ copyright }}"

!define INPUT_DIR "{{ input_dir }}"
!define LICENSE_FILE "{{ license_file }}"
!define MAIN_BINARY_NAME "${APP_NAME}"
!define NATIVE_MESSAGING_HOST_BINARY_NAME "{{ native_messaging_host_binary_name }}"
!define CLI_BINARY_NAME "{{ cli_binary_name }}"
!define NATIVE_MESSAGING_HOST_NAME "{{ native_messaging_host_name }}"

!define SIDEBAR_IMAGE "{{ sidebar_image_file }}"
!define HEADER_IMAGE "{{ header_image_file }}"
!define ICON_FILE "{{ icon_file }}"

!define REG_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define REG_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define REG_APP_KEY "Software\${APP_NAME}"

; icon for this installer!

Icon "${ICON_FILE}"
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"

!if "${SIDEBAR_IMAGE}" != ""
  !define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDEBAR_IMAGE}"

  !define MUI_UNWELCOMEFINISHPAGE_BITMAP "${SIDEBAR_IMAGE}"
!endif

!if "${HEADER_IMAGE}" != ""
  !define MUI_HEADERIMAGE
  !define MUI_HEADERIMAGE_BITMAP  "${HEADER_IMAGE}"

  !define MUI_UNHEADERIMAGE
  !define MUI_UNHEADERIMAGE_BITMAP "${HEADER_IMAGE}"
!endif

VIProductVersion "${APP_VERSION_WITH_BUILD}"
VIAddVersionKey "ProductName" "${APP_DISPLAY_NAME}"
VIAddVersionKey "FileDescription" "${APP_DISPLAY_NAME}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${APP_VERSION_WITH_BUILD}"
VIAddVersionKey "ProductVersion" "${APP_VERSION_WITH_BUILD}"

Name "${APP_DISPLAY_NAME}"
OutFile "{{ output_file }}"

InstallDir "$LOCALAPPDATA\${APP_NAME}"
; an update goes where the app is
InstallDirRegKey HKCU "${REG_APP_KEY}" "InstallPath"



!define INSTALL_DIR `$INSTDIR`
; The window of the setup is the app's own (`src/setup.rs`): this file unpacks the program, which
; asks for the folder and runs this file again silently. The classic pages below show only when that
; window can't open.
Function .onInit
    ${If} ${Silent}
        Return
    ${Endif}
    InitPluginsDir
    File "/oname=$PLUGINSDIR\AtlasSetup.exe" "${INPUT_DIR}\${MAIN_BINARY_NAME}.exe"
    ExecWait '"$PLUGINSDIR\AtlasSetup.exe" --setup "$EXEPATH" {{ installed_bytes }}' $0
    ${If} $0 == 0
        SetErrorLevel 0
        Quit
    ${Endif}
FunctionEnd

; /SETUP: the setup window runs it, and starts the app itself
Var Parameters
!macro hasOption option result
    ClearErrors
    ${GetParameters} $Parameters
    ${GetOptions} $Parameters "${option}" ${result}
    ${If} ${Errors}
        StrCpy ${result} "0"
    ${Else}
        StrCpy ${result} "1"
    ${Endif}
    ClearErrors
!macroend

Function un.onInit
    ${If} ${Silent}
        Return
    ${Endif}
    ${IfNot} ${FileExists} "$INSTDIR\${MAIN_BINARY_NAME}.exe"
        Return
    ${Endif}
    InitPluginsDir
    CopyFiles /SILENT "$INSTDIR\${MAIN_BINARY_NAME}.exe" "$PLUGINSDIR\AtlasSetup.exe"
    ExecWait '"$PLUGINSDIR\AtlasSetup.exe" --setup-remove "$INSTDIR"' $0
    ${If} $0 == 0
        SetErrorLevel 0
        Quit
    ${Endif}
FunctionEnd

; configure instfiles page
!define MUI_FINISHPAGE_NOAUTOCLOSE
!define MUI_INSTFILESPAGE_NOAUTOCLOSE

; configure finish page
!define MUI_FINISHPAGE_LINK "Open project in GitHub"
!define MUI_FINISHPAGE_LINK_LOCATION "${SOURCE_CODE_URL}"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary

;Installation Pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

;Uninstallation Pages
!insertmacro MUI_UNPAGE_WELCOME
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; set language
!insertmacro MUI_LANGUAGE "English"

; a macro clear files to cleanup installation folder
!macro clearFiles
    RmDir /r "${INSTALL_DIR}\app"
    RmDir /r "${INSTALL_DIR}\runtime"
    RmDir /r "${INSTALL_DIR}\tools"
    RmDir /r "${INSTALL_DIR}\extension"
    Delete "${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe"
    Delete "${INSTALL_DIR}\${MAIN_BINARY_NAME}.ico"
    Delete "${INSTALL_DIR}\${CLI_BINARY_NAME}.exe"
    Delete "${INSTALL_DIR}\${NATIVE_MESSAGING_HOST_BINARY_NAME}.exe"
    Delete "${INSTALL_DIR}\LICENSE.txt"
    Delete "${INSTALL_DIR}\LICENSE-APACHE.txt"
    Delete "${INSTALL_DIR}\NOTICE.txt"
    Delete "${INSTALL_DIR}\*.atlas-old"
    Delete "${INSTALL_DIR}\uninstall.exe"
    RmDir "${INSTALL_DIR}"
!macroend

Function RunMainBinary
   Exec "${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe"
FunctionEnd

!macro closeProcess executableName
    DetailPrint "Stopping Executable ${executableName}"

    ${If} "$EXEFILE" != "${executableName}"
        nsExec::ExecToLog 'taskkill /F /IM "${executableName}"'
        Pop $0
    ${Else}
        DetailPrint "It seems that installer file name is same as executable name"
        DetailPrint "Please close app manually"
        StrCpy $0 "1"
    ${Endif}
!macroend

; Function RestorePreviousInstallLocation
;     ReadRegStr $4 SHCTX "${REG_APP_KEY}" "InstallPath"
;     ${if} $4 != ""
;         StrCpy $INSTDIR $4
;     ${endif}
; FunctionEnd

; I should improve this.
!macro closeApp
    !insertmacro closeProcess "${NATIVE_MESSAGING_HOST_BINARY_NAME}.exe"
    !insertmacro closeProcess "${CLI_BINARY_NAME}.exe"
    !insertmacro closeProcess "${MAIN_BINARY_NAME}.exe"

    ${If} $0 == "0"
        Sleep 500
        BringToFront ; when we sleep it seems that window goes down
        DetailPrint "Current app stopped successfully"
    ${Endif}
!macroend

!macro CreateStartMenu
	createDirectory "$SMPROGRAMS\${APP_DISPLAY_NAME}"
	createShortCut "$SMPROGRAMS\${APP_DISPLAY_NAME}\${APP_DISPLAY_NAME}.lnk" "${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe"
!macroend

!macro RemoveStartMenu
	RmDir /r "$SMPROGRAMS\${APP_DISPLAY_NAME}"
!macroend

!macro RemoveUserData
	RMDir /r "$PROFILE\${APP_DATA_DIR_NAME}"
	RmDir /r "${INSTALL_DIR}\${APP_DATA_DIR_NAME}"
!macroend

!macro CreateDesktopShortcut
    CreateShortcut "$DESKTOP\${APP_DISPLAY_NAME}.lnk" "${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe"
!macroend

!macro RemoveDesktopShortCut
	Delete "$DESKTOP\${APP_DISPLAY_NAME}.lnk"
!macroend

Function .onInstSuccess
    ; Check if the installer is running in silent mode
    ${If} ${Silent}
        ; In silent mode, always run the app
        !insertmacro hasOption "/SETUP" $1
        ${If} $1 == "0"
            Call RunMainBinary
        ${Endif}
    ${Endif}
FunctionEnd

Section "${APP_DISPLAY_NAME}"
    SectionInstType RO

    ; an update makes no shortcut the user did not want or removed
    StrCpy $2 "0"
    StrCpy $3 "0"
    !insertmacro hasOption "/SETUP" $1
    ${If} ${Silent}
    ${AndIf} $1 == "0"
    ${AndIf} ${FileExists} "${INSTALL_DIR}\uninstall.exe"
        ${IfNot} ${FileExists} "$SMPROGRAMS\${APP_DISPLAY_NAME}\*.lnk"
            StrCpy $2 "1"
        ${Endif}
        ${IfNot} ${FileExists} "$DESKTOP\${APP_DISPLAY_NAME}.lnk"
            StrCpy $3 "1"
        ${Endif}
    ${ElseIf} $1 == "1"
        !insertmacro hasOption "/NOSTARTMENU" $2
        !insertmacro hasOption "/NODESKTOP" $3
    ${Endif}

    DetailPrint "Closing app (if any)"
    !insertmacro closeApp
    DetailPrint "clearing old app (if any)"
    !insertmacro clearFiles
    DetailPrint "writing new data"
    SetOutPath "${INSTALL_DIR}"
    CreateDirectory "${INSTALL_DIR}"

    ClearErrors
    WriteUninstaller "${INSTALL_DIR}\uninstall.exe"

    File /r "${INPUT_DIR}\"
    ${If} ${Errors}
        DetailPrint "The files could not be written"
        SetErrorLevel 3
        Abort
    ${Endif}


    ; Registry information for add/remove programs
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "DisplayName" "${APP_DISPLAY_NAME}"
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "DisplayIcon" "$\"${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe$\""
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "InstallLocation" "$\"${INSTALL_DIR}$\""
    WriteRegStr SHCTX "${REG_UNINSTALL_KEY}" "UninstallString" "$\"${INSTALL_DIR}\uninstall.exe$\""
    WriteRegDWORD SHCTX "${REG_UNINSTALL_KEY}" "EstimatedSize" "{{ installed_kb }}"
    WriteRegDWORD SHCTX "${REG_UNINSTALL_KEY}" "NoModify" "1"
    WriteRegDWORD SHCTX "${REG_UNINSTALL_KEY}" "NoRepair" "1"

    ; Registry keys for app installation path and version
    WriteRegStr SHCTX "${REG_APP_KEY}" "InstallPath" "${INSTALL_DIR}"
    WriteRegStr SHCTX "${REG_APP_KEY}" "Version" "${APP_VERSION}"
SectionEnd

Section "Start Menu"
    ${If} $2 != "1"
        !insertmacro CreateStartMenu
    ${Endif}
SectionEnd

Section "Desktop Shortcut"
    ${If} $3 != "1"
        !insertmacro CreateDesktopShortcut
    ${Endif}
SectionEnd

Section /o "un.Remove User Data"
    ; this section runs before "Uninstall": a running app keeps its files open and writes them again
    !insertmacro closeApp
    !insertmacro RemoveUserData
SectionEnd

Section "Uninstall"
    SectionInstType RO

    !insertmacro closeApp
    ; the box of the setup window
    !insertmacro hasOption "/DATA" $1
    ${If} $1 == "1"
        !insertmacro RemoveUserData
    ${Endif}
    !insertmacro clearFiles

    !insertmacro RemoveStartMenu
    !insertmacro RemoveDesktopShortCut

    DeleteRegKey SHCTX "${REG_UNINSTALL_KEY}"
    DeleteRegKey SHCTX "${REG_APP_KEY}"

    ; the browsers must not look for this native messaging host any more;
    ; keys of another installation stay
    ReadRegStr $1 HKCU "Software\Mozilla\NativeMessagingHosts\${NATIVE_MESSAGING_HOST_NAME}" ""
    ${If} $1 == "$PROFILE\${APP_DATA_DIR_NAME}\config\native_messaging\firefox\${NATIVE_MESSAGING_HOST_NAME}.json"
        DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\${NATIVE_MESSAGING_HOST_NAME}"
    ${Endif}
    ReadRegStr $1 HKCU "Software\Google\Chrome\NativeMessagingHosts\${NATIVE_MESSAGING_HOST_NAME}" ""
    ${If} $1 == "$PROFILE\${APP_DATA_DIR_NAME}\config\native_messaging\chrome\${NATIVE_MESSAGING_HOST_NAME}.json"
        DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\${NATIVE_MESSAGING_HOST_NAME}"
    ${Endif}

    ; remove auto start on boot registry (`shell::set_auto_start`), unless another copy of the app set it
    ReadRegStr $1 HKCU "${REG_RUN_KEY}" "${APP_DISPLAY_NAME}"
    ${If} $1 == '"${INSTALL_DIR}\${MAIN_BINARY_NAME}.exe" --background'
        DeleteRegValue HKCU "${REG_RUN_KEY}" "${APP_DISPLAY_NAME}"
    ${Endif}
SectionEnd
