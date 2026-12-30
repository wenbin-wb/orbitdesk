Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "MUI2.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "1.0.0"
!endif
!ifndef VI_VERSION
  !define VI_VERSION "1.0.0.0"
!endif
!ifndef SOURCE_DIR
  !define SOURCE_DIR "..\build\OrbitDesk-win32-x64"
!endif
!ifndef OUTPUT_FILE
  !define OUTPUT_FILE "..\build\OrbitDesk-windows-x64-setup.exe"
!endif

Name "OrbitDesk"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\OrbitDesk"
InstallDirRegKey HKCU "Software\OrbitDesk" "InstallDir"
BrandingText "OrbitDesk"
ShowInstDetails show
ShowUninstDetails show

VIProductVersion "${VI_VERSION}"
VIAddVersionKey "ProductName" "OrbitDesk"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "FileDescription" "OrbitDesk Installer"
VIAddVersionKey "FileVersion" "${VI_VERSION}"
VIAddVersionKey "LegalCopyright" "OrbitDesk"

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\OrbitDesk.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Section "OrbitDesk" SEC_MAIN
  SetShellVarContext current
  RMDir /r "$INSTDIR"
  CreateDirectory "$INSTDIR"
  SetOutPath "$INSTDIR"
  File /r "${SOURCE_DIR}\*.*"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  WriteRegStr HKCU "Software\OrbitDesk" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "DisplayName" "OrbitDesk"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "Publisher" "OrbitDesk"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "DisplayIcon" "$INSTDIR\OrbitDesk.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk" "NoRepair" 1

  CreateDirectory "$SMPROGRAMS\OrbitDesk"
  CreateShortcut "$SMPROGRAMS\OrbitDesk\OrbitDesk.lnk" "$INSTDIR\OrbitDesk.exe"
  CreateShortcut "$SMPROGRAMS\OrbitDesk\Uninstall OrbitDesk.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\OrbitDesk.lnk" "$INSTDIR\OrbitDesk.exe"
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$DESKTOP\OrbitDesk.lnk"
  Delete "$SMPROGRAMS\OrbitDesk\OrbitDesk.lnk"
  Delete "$SMPROGRAMS\OrbitDesk\Uninstall OrbitDesk.lnk"
  RMDir "$SMPROGRAMS\OrbitDesk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OrbitDesk"
  DeleteRegKey HKCU "Software\OrbitDesk"
  RMDir /r "$INSTDIR"
SectionEnd
