; Per-user Windows installer for Relay. Built by build.sh and by the release
; workflow. Relay updates itself by running it with /S.
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"

Name "Relay"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Relay"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Relay"
!define MUI_FINISHPAGE_RUN "$INSTDIR\relay-desktop.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Relay requiere Windows de 64 bits."
    Abort
  ${EndIf}
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  ; An update starts while the old Relay is still closing: wait up to 30 s.
  ${If} ${Silent}
    StrCpy $0 0
    ${Do}
      ClearErrors
      Delete "$INSTDIR\relay-desktop.exe"
      ${IfNot} ${Errors}
        ${ExitDo}
      ${EndIf}
      Sleep 500
      IntOp $0 $0 + 1
    ${LoopUntil} $0 >= 60
  ${EndIf}
  File "${GUI_EXE}"
  File "${CLI_EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Relay.lnk" "$INSTDIR\relay-desktop.exe"
  ; Don't bring back a desktop shortcut the user deleted.
  ${IfNot} ${Silent}
    CreateShortcut "$DESKTOP\Relay.lnk" "$INSTDIR\relay-desktop.exe"
  ${EndIf}
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "Relay"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\relay-desktop.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  ${If} ${Silent}
    Exec '"$INSTDIR\relay-desktop.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\relay-desktop.exe"
  Delete "$INSTDIR\relay.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Relay.lnk"
  Delete "$DESKTOP\Relay.lnk"
  DeleteRegKey HKCU "${UNINSTKEY}"
SectionEnd
