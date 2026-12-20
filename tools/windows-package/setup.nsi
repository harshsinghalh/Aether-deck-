Unicode true
RequestExecutionLevel user
ManifestDPIAware true
!include "MUI2.nsh"
!include "x64.nsh"
Name "AetherDeck 0.2.1"
OutFile "${DEST}"
InstallDir "$LOCALAPPDATA\Programs\AetherDeck\0.2.1"
SetCompressor /SOLID lzma
VIProductVersion "0.2.1.0"
VIAddVersionKey "FileDescription" "AetherDeck host setup (x64 test build)"
VIAddVersionKey "FileVersion" "0.2.1"
VIAddVersionKey "ProductName" "AetherDeck"
VIAddVersionKey "LegalCopyright" "AetherDeck contributors"
!define MUI_WELCOMEPAGE_TEXT "Install the AetherDeck Windows x64 test build for your user account. Close any running AetherDeck windows and streams first. Pairing needs an Android phone on your private network."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\aether-host-ui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open AetherDeck"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK "AetherDeck requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  File "${PAYLOAD}\aether-host-ui.exe"
  File "${PAYLOAD}\aether-host-daemon.exe"
  File "${PAYLOAD}\aether-lid-watchdog.exe"
  File "${PAYLOAD}\aether-touch-daemon.dex"
  File "${PAYLOAD}\libopus-0.dll"
  File "${PAYLOAD}\OPUS-LICENSE.txt"
  File "${PAYLOAD}\rust-notices.txt"
  File "${PAYLOAD}\Game-controls.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\AetherDeck 0.2.1.lnk" "$INSTDIR\aether-host-ui.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AetherDeck021" "DisplayName" "AetherDeck 0.2.1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AetherDeck021" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\aether-host-ui.exe"
  Delete "$INSTDIR\aether-host-daemon.exe"
  Delete "$INSTDIR\aether-lid-watchdog.exe"
  Delete "$INSTDIR\aether-touch-daemon.dex"
  Delete "$INSTDIR\libopus-0.dll"
  Delete "$INSTDIR\OPUS-LICENSE.txt"
  Delete "$INSTDIR\rust-notices.txt"
  Delete "$INSTDIR\Game-controls.md"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$SMPROGRAMS\AetherDeck 0.2.1.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AetherDeck021"
  RMDir "$INSTDIR"
SectionEnd
