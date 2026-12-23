; Conefin installer, for the current user (no administrator rights).
; makensis -DVERSION=x.y.z installer/conefin.nsi   (see installer/build.sh)
; -DTEST: isolated variant, everything goes to %TEMP%\ConefinSetupTest.
Unicode true
!include MUI2.nsh
!include x64.nsh
!include FileFunc.nsh

!ifdef TEST
  !define APP "ConefinTest"
  !define DIR "$TEMP\ConefinSetupTest\app"
  !define DESK "$TEMP\ConefinSetupTest"
  !define MENU "$TEMP\ConefinSetupTest\menu"
!else
  !define APP "Conefin"
  !define DIR "$LOCALAPPDATA\Programs\Conefin"
  !define DESK "$DESKTOP"
  !define MENU "$SMPROGRAMS"
!endif
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"

Name "Conefin"
OutFile "${OUT}"
InstallDir "${DIR}"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "Conefin ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "Conefin"
VIAddVersionKey /LANG=0 "FileDescription" "Conefin installer"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "LegalCopyright" "GPL-2.0"

!define MUI_ICON "../assets/icon.ico"
!define MUI_UNICON "../assets/icon.ico"
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\Conefin.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Conefin"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Waits until the installed executable is no longer in use.
!macro WaitClosed un
Function ${un}WaitClosed
  retry:
    IfFileExists "$INSTDIR\Conefin.exe" 0 done
    ClearErrors
    FileOpen $0 "$INSTDIR\Conefin.exe" a
    IfErrors 0 free
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Conefin is open. Close it, then click Retry." /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Abort
  free:
    FileClose $0
  done:
FunctionEnd
!macroend
!insertmacro WaitClosed ""
!insertmacro WaitClosed "un."

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Conefin requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section "Conefin"
  SectionIn RO
  Call WaitClosed
  SetOutPath "$INSTDIR"
  File "/oname=Conefin.exe" "../dist/Conefin.exe"
  File "/oname=LICENSE.txt" "../LICENSE"
  RMDir /r "$INSTDIR\vlc"
  SetOutPath "$INSTDIR\vlc"
  File /r "../dist/vlc/*.*"
  SetOutPath "$INSTDIR"
  ; Plugin index, so that VLC starts quickly.
  nsExec::Exec '"$INSTDIR\vlc\vlc-cache-gen.exe" "$INSTDIR\vlc\plugins"'
  Pop $0
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "${MENU}"
  CreateShortcut "${MENU}\Conefin.lnk" "$INSTDIR\Conefin.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Conefin"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\Conefin.exe"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" $0
SectionEnd

Section "Desktop shortcut"
  CreateShortcut "${DESK}\Conefin.lnk" "$INSTDIR\Conefin.exe"
SectionEnd

Section "Uninstall"
  Call un.WaitClosed
  Delete "$INSTDIR\Conefin.exe"
  Delete "$INSTDIR\LICENSE.txt"
  RMDir /r "$INSTDIR\vlc"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "${MENU}\Conefin.lnk"
  Delete "${DESK}\Conefin.lnk"
  DeleteRegKey HKCU "${KEY}"
!ifndef TEST
  IfFileExists "$LOCALAPPDATA\Conefin\*.*" 0 keep
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete your settings and your Jellyfin login?" /SD IDNO IDNO keep
  RMDir /r "$LOCALAPPDATA\Conefin"
  keep:
!endif
SectionEnd
