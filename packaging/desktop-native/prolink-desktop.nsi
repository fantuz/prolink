; SPDX-License-Identifier: GPL-3.0-only
; Native Prolink Desktop (PR1, alongside the Tk app). Adapted from
; packaging/desktop/prolink.nsi with the payload fixed to prolink-desktop.exe,
; prolink.exe and LICENSE and the same reparse checks, but a DISTINCT identity
; (dir, uninstall key, Start Menu entry) so it coexists with the Tk install.
; PR2 takes over the shared identity.
; Build: makensis /NOCD /DAPP_VERSION=x.y.z /DNATIVE_ARCH=34404|43620 /DOUT_FILE=name.exe
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /FINAL lzma
SetCompressorDictSize 16

Name "Prolink Desktop (preview)"
Caption "Prolink Desktop (preview) ${APP_VERSION} Setup"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Prolink Desktop Preview"
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "LegalCopyright" "Copyright Prolink contributors"
VIAddVersionKey "ProductName" "Prolink Desktop (preview)"
VIAddVersionKey "FileDescription" "Prolink Desktop preview per-user setup"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\fantuz.ProlinkDesktopPreview"
!include "LogicLib.nsh"
LicenseData "payload\LICENSE"
Page license
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

; Keep these statuses in sync with package_desktop.py. Silent qualification
; reports the specific guard rather than a generic NSIS failure.
!macro FailSetup code message
  MessageBox MB_OK|MB_ICONSTOP "${message}" /SD IDOK
  SetErrorLevel ${code}
  Quit
!macroend

!macro RejectReparse path
  ; INVALID_FILE_ATTRIBUTES is a 32-bit sentinel, so compare numerically
  ; and consult the last error before treating a missing path as harmless.
  ; File/path-not-found are normal for new installs; access denied is not.
  StrCpy $3 -1
  System::Call 'kernel32::GetFileAttributesW(w"${path}")i.r3?e'
  Pop $4
  ${If} $3 = -1
    ${If} $4 <> 2
    ${AndIf} $4 <> 3
      !insertmacro FailSetup 21 "Cannot inspect the Prolink Desktop installation path (Windows error $4): ${path}"
    ${EndIf}
  ${Else}
    IntOp $3 $3 & 0x400
    ${If} $3 <> 0
      !insertmacro FailSetup 22 "This Prolink Desktop installation path contains a link or junction: ${path}"
    ${EndIf}
  ${EndIf}
!macroend

!macro CheckOwnedPaths
  !insertmacro RejectReparse "$LOCALAPPDATA\Programs"
  !insertmacro RejectReparse "$INSTDIR"
  !insertmacro RejectReparse "$INSTDIR\Uninstall.exe"
  !insertmacro RejectReparse "$SMPROGRAMS\Prolink Desktop (preview)"
  !insertmacro RejectReparse "$SMPROGRAMS\Prolink Desktop (preview)\Prolink Desktop (preview).lnk"
  !insertmacro RejectReparse "$INSTDIR\prolink-desktop.exe"
  !insertmacro RejectReparse "$INSTDIR\prolink.exe"
  !insertmacro RejectReparse "$INSTDIR\LICENSE"
!macroend

Function .onInit
  SetShellVarContext current
  ; Intentionally discard NSIS's /D option. This package installs only here,
  ; so install/uninstall cannot be pointed at a library or unrelated program.
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Prolink Desktop Preview"
  ; Use the same stack/pointer convention as NSIS Include/x64.nsh.
  ; GetNativeSystemInfo can describe emulation instead of native ARM64.
  ; The native USHORT is written into zero-initialized 32-bit storage.
  StrCpy $1 0
  StrCpy $2 0
  System::Call kernel32::GetCurrentProcess()p.s
  System::Call kernel32::IsWow64Process2(ps,*i,*i0s)i.r2
  Pop $1
  ${If} $2 = 0
    !insertmacro FailSetup 20 "Setup could not determine the native Windows architecture."
  ${EndIf}
  ${If} $1 <> ${NATIVE_ARCH}
    !insertmacro FailSetup 20 "This installer is for a different Windows architecture (native machine $1; expected ${NATIVE_ARCH})."
  ${EndIf}
  !insertmacro CheckOwnedPaths
  IfFileExists "$INSTDIR\*.*" 0 checkDone
  IfFileExists "$INSTDIR\Uninstall.exe" checkDone 0
  !insertmacro FailSetup 23 "The Prolink Desktop directory already exists but has no Prolink uninstaller. Move your files out of that directory before installing."
checkDone:
FunctionEnd

Function un.onInit
  SetShellVarContext current
  StrCmp "$INSTDIR" "$LOCALAPPDATA\Programs\Prolink Desktop Preview" locationOk
  !insertmacro FailSetup 24 "The Prolink Desktop uninstaller is outside the expected per-user location."
locationOk:
  !insertmacro CheckOwnedPaths
FunctionEnd

Section "Prolink Desktop (preview)"
  SetOverwrite on
  ClearErrors
  SetOutPath "$INSTDIR"
  File "payload\prolink-desktop.exe"
  File "payload\prolink.exe"
  File "payload\LICENSE"
  IfErrors installError
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\Prolink Desktop (preview)"
  CreateShortCut "$SMPROGRAMS\Prolink Desktop (preview)\Prolink Desktop (preview).lnk" "$INSTDIR\prolink-desktop.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Prolink Desktop (preview)"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Prolink contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/fantuz/prolink"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\prolink-desktop.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  IfErrors installError installDone
installError:
  !insertmacro FailSetup 25 "Unable to write the per-user installation. Close Prolink Desktop and try again."
installDone:
SectionEnd

Section "Uninstall"
  ; Remove only explicitly packaged files. Never delete profile settings,
  ; user libraries, or untracked files from the install directory.
  SetOutPath "$TEMP"
  ClearErrors
  Delete "$INSTDIR\prolink-desktop.exe"
  Delete "$INSTDIR\prolink.exe"
  Delete "$INSTDIR\LICENSE"
  IfErrors uninstallError
  Delete "$SMPROGRAMS\Prolink Desktop (preview)\Prolink Desktop (preview).lnk"
  RMDir "$SMPROGRAMS\Prolink Desktop (preview)"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Goto uninstallDone
uninstallError:
  !insertmacro FailSetup 26 "Unable to remove packaged files. Close Prolink Desktop and try again."
uninstallDone:
SectionEnd
