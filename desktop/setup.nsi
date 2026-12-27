; Installs for the current person only, so Windows never asks for an administrator.
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh
; Build with -DARM for the version that only runs on Windows for ARM.
!define APP "RustyAudiobooks"
!define GONE "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
Name "${APP}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "${GONE}" "InstallLocation"
RequestExecutionLevel user
ManifestDPIAware true
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "GPL-3.0"
!define MUI_ICON "icon.ico"
!define MUI_UNICON "icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP}.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; A running copy keeps its file in use. It needs a moment to save the place and close after starting an update.
!macro Wait un
Function ${un}WaitForApp
  StrCpy $0 0
  again:
    IfFileExists "$INSTDIR\${APP}.exe" 0 done
    ClearErrors
    FileOpen $1 "$INSTDIR\${APP}.exe" a
    IfErrors busy
    FileClose $1
    Goto done
  busy:
    IntOp $0 $0 + 1
    Sleep 500
    IntCmp $0 16 ask again again
  ask:
    IfSilent give
    MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "Close ${APP}, then choose Retry." IDRETRY retry
  give:
    Abort
  retry:
    StrCpy $0 14
    Goto again
  done:
FunctionEnd
!macroend
!insertmacro Wait ""
!insertmacro Wait "un."

!ifdef ARM
Function .onInit
  ${IfNot} ${IsNativeARM64}
    MessageBox MB_OK|MB_ICONINFORMATION "This version is for ARM computers, such as Snapdragon laptops. Get RustyAudiobooks-Setup.exe instead." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd
!endif

Section
  Call WaitForApp
  SetOutPath "$INSTDIR"
  File "${EXE}"
  File "/oname=Licence.txt" "../LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${APP}.exe"
  WriteRegStr HKCU "${GONE}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${GONE}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${GONE}" "DisplayIcon" "$INSTDIR\${APP}.exe"
  WriteRegStr HKCU "${GONE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${GONE}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${GONE}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${GONE}" "NoModify" 1
  WriteRegDWORD HKCU "${GONE}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Call un.WaitForApp
  Delete "$INSTDIR\${APP}.exe"
  Delete "$INSTDIR\Licence.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}.lnk"
  DeleteRegKey HKCU "${GONE}"
  ; Only if the sign-in link still points at this copy; another Audiobookshelf app may have claimed it since.
  ReadRegStr $0 HKCU "Software\Classes\audiobookshelf\shell\open\command" ""
  StrCmp $0 '"$INSTDIR\${APP}.exe" "%1"' 0 +2
    DeleteRegKey HKCU "Software\Classes\audiobookshelf"
  IfSilent keep
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete your downloads, sign-in and settings from this computer? Nothing on your server is touched." IDNO keep
    RMDir /r "$LOCALAPPDATA\${APP}"
  keep:
SectionEnd
