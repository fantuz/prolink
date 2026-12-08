; SPDX-License-Identifier: GPL-3.0-only
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /FINAL lzma
SetCompressorDictSize 16

Name "Prolink Desktop"
Caption "Prolink Desktop ${APP_VERSION} Setup"
OutFile "Prolink-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Prolink Desktop"
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "LegalCopyright" "Copyright Prolink contributors"
VIAddVersionKey "ProductName" "Prolink Desktop"
VIAddVersionKey "FileDescription" "Prolink Desktop per-user setup"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\fantuz.ProlinkDesktop"
!include "LogicLib.nsh"
LicenseData "payload\LICENSE"
Page license
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!macro RejectReparse path
  System::Call 'kernel32::GetFileAttributesW(w "${path}") i .r3'
  ${If} $3 != -1
    IntOp $3 $3 & 0x400
    ${If} $3 != 0
      MessageBox MB_OK|MB_ICONSTOP "This Prolink Desktop install path contains a link or junction. Choose a Windows profile without a redirected app directory." /SD IDOK
      SetErrorLevel 1
      Quit
    ${EndIf}
  ${EndIf}
!macroend

!macro CheckOwnedPaths
  !insertmacro RejectReparse "$LOCALAPPDATA\Programs"
  !insertmacro RejectReparse "$INSTDIR"
  !insertmacro RejectReparse "$INSTDIR\Uninstall.exe"
  !insertmacro RejectReparse "$SMPROGRAMS\Prolink Desktop"
  !insertmacro RejectReparse "$SMPROGRAMS\Prolink Desktop\Prolink Desktop.lnk"
  !include "check-paths.nsh"
!macroend

Function .onInit
  SetShellVarContext current
  ; Intentionally discard NSIS's /D option. This package installs only here,
  ; so install/uninstall cannot be pointed at a library or unrelated program.
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Prolink Desktop"
  ; GetNativeSystemInfo can describe emulation instead of native ARM64.
  ; USHORT outputs occupy the low 16 bits of zero-initialized pointer data.
  StrCpy $1 0
  StrCpy $2 0
  System::Call 'kernel32::IsWow64Process2(p -1, *i 0, *i 0 .r1) i .r2'
  ${If} $2 == 0
  ${OrIf} $1 != ${NATIVE_ARCH}
    MessageBox MB_OK|MB_ICONSTOP "This installer is for a different Windows architecture." /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
  !insertmacro CheckOwnedPaths
  IfFileExists "$INSTDIR\*.*" 0 checkDone
  IfFileExists "$INSTDIR\Uninstall.exe" checkDone 0
  MessageBox MB_OK|MB_ICONSTOP "The Prolink Desktop directory already exists but has no Prolink uninstaller. Move your files out of that directory before installing." /SD IDOK
  SetErrorLevel 1
  Quit
checkDone:
FunctionEnd

Function un.onInit
  SetShellVarContext current
  StrCmp "$INSTDIR" "$LOCALAPPDATA\Programs\Prolink Desktop" locationOk
  SetErrorLevel 1
  Quit
locationOk:
  !insertmacro CheckOwnedPaths
FunctionEnd

Section "Prolink Desktop"
  SetOverwrite on
  ClearErrors
  !include "install-files.nsh"
  IfErrors installError
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\Prolink Desktop"
  CreateShortCut "$SMPROGRAMS\Prolink Desktop\Prolink Desktop.lnk" "$INSTDIR\ProlinkDesktop.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Prolink Desktop"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Prolink contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/fantuz/prolink"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\ProlinkDesktop.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  IfErrors installError installDone
installError:
  SetErrorLevel 1
  Abort "Unable to install. Close Prolink Desktop and try again."
installDone:
SectionEnd

Section "Uninstall"
  ; Remove only explicitly packaged files. Never delete profile settings,
  ; user libraries, or untracked files from the install directory.
  SetOutPath "$TEMP"
  ClearErrors
  !include "uninstall-files.nsh"
  IfErrors uninstallError
  Delete "$SMPROGRAMS\Prolink Desktop\Prolink Desktop.lnk"
  RMDir "$SMPROGRAMS\Prolink Desktop"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Goto uninstallDone
uninstallError:
  SetErrorLevel 1
  Abort "Unable to uninstall. Close Prolink Desktop and try again."
uninstallDone:
SectionEnd
