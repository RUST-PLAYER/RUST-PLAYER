; Builds a single Windows installer that detects the host architecture and runs
; the matching native (x64 or x86) installer silently.
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define APP_NAME "Rust Player"
!define INSTALLER_DIR "${__FILEDIR__}\..\dist"

Name "${APP_NAME} Setup"
OutFile "${INSTALLER_DIR}\rust-player-windows-universal-setup.exe"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
RequestExecutionLevel user

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  InitPluginsDir

  ; A 32-bit NSIS installer runs under WOW64 on 64-bit Windows, where
  ; PROCESSOR_ARCHITEW6432 holds the native architecture.
  ReadEnvStr $0 "PROCESSOR_ARCHITEW6432"
  ${If} $0 == ""
    ReadEnvStr $0 "PROCESSOR_ARCHITECTURE"
  ${EndIf}

  ${If} $0 == "AMD64"
    DetailPrint "Installing the 64-bit version of ${APP_NAME}..."
    File /oname=$PLUGINSDIR\rust-player-x64-setup.exe "${INSTALLER_DIR}\rust-player-windows-x64-setup.exe"
    ExecWait '"$PLUGINSDIR\rust-player-x64-setup.exe" /S' $1
  ${Else}
    DetailPrint "Installing the 32-bit version of ${APP_NAME}..."
    File /oname=$PLUGINSDIR\rust-player-x86-setup.exe "${INSTALLER_DIR}\rust-player-windows-x86-setup.exe"
    ExecWait '"$PLUGINSDIR\rust-player-x86-setup.exe" /S' $1
  ${EndIf}

  ${If} $1 != 0
    MessageBox MB_ICONSTOP "${APP_NAME} installation failed (exit code $1)."
    Abort
  ${EndIf}
SectionEnd
