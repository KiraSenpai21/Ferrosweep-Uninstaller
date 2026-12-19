; Ferrosweep setup: installs ferrosweep.exe for all users, with Start menu
; (and optional desktop) shortcuts, an entry in Windows' installed-programs
; list and an uninstaller.
;
; Build (NSIS 3):
;   makensis -DVERSION=0.3.0 -DEXE=C:\full\path\ferrosweep.exe -DOUTFILE=C:\full\path\Ferrosweep-Setup-0.3.0.exe installer\ferrosweep.nsi
; makensis works from this script's folder, so give EXE and OUTFILE as full
; paths.
;
; Silent install:   Ferrosweep-Setup.exe /S [/D=C:\Some\Folder]   (/D last, no quotes)
; Silent uninstall: "C:\Program Files\Ferrosweep\uninstall.exe" /S  (keeps backups)

!pragma warning error all

!ifndef VERSION
  !error "Pass the version: makensis -DVERSION=x.y.z ..."
!endif
!ifndef EXE
  !error "Pass the built program: makensis -DEXE=path\to\ferrosweep.exe ..."
!endif
!ifndef OUTFILE
  !define OUTFILE "Ferrosweep-Setup-${VERSION}.exe"
!endif

!define APP "Ferrosweep"
!define PUBLISHER "Ferrosweep project"
!define URL "https://github.com/KiraSenpai21/Ferrosweep-Uninstaller"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Ferrosweep"
; The repository folder, as a full path: relative paths in File commands
; are not reliable on Windows.
!define ROOT "${__FILEDIR__}\.."

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel admin
ManifestDPIAware true

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP}"
BrandingText "${APP} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} setup"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "GPL-3.0-or-later"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "nsDialogs.nsh"

!define MUI_ICON "${ROOT}\assets\ferrosweep.ico"
!define MUI_UNICON "${ROOT}\assets\ferrosweep.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC

; ---------------------------------------------------------------- pages

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ROOT}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\ferrosweep.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Run ${APP}"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
UninstPage custom un.OptionsPage un.OptionsPageLeave
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ------------------------------------------------------------- install

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "${APP} needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  ; Upgrading: install over the existing copy, wherever it is.
  ReadRegStr $0 HKLM "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

Section "${APP} (required)" SecCore
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"

  ; ferrosweep.exe may be open (an upgrade): ask to close it and retry.
  ClearErrors
  retry:
  File "/oname=ferrosweep.exe" "${EXE}"
  ${If} ${Errors}
    ClearErrors
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${APP} is running. Close it, then click Retry." /SD IDCANCEL IDRETRY retry
    Abort "${APP} was running, so it could not be updated."
  ${EndIf}

  File "/oname=LICENSE.txt" "${ROOT}\LICENSE"
  File "${ROOT}\README.md"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortCut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\ferrosweep.exe" "" "$INSTDIR\ferrosweep.exe" 0

  ; The entry in Windows' installed-programs list.
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\ferrosweep.exe,0"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "${URL}"
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Desktop shortcut" SecDesktop
  SetShellVarContext all
  CreateShortCut "$DESKTOP\${APP}.lnk" "$INSTDIR\ferrosweep.exe" "" "$INSTDIR\ferrosweep.exe" 0
SectionEnd

; ----------------------------------------------------------- uninstall

Var DeleteBackups
Var DeleteBackupsBox

Function un.onInit
  SetRegView 64
  StrCpy $DeleteBackups ${BST_UNCHECKED}
FunctionEnd

Function un.OptionsPage
  !insertmacro MUI_HEADER_TEXT "Backups" "Choose whether to keep Ferrosweep's backups."
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateLabel} 0 0 100% 36u "Ferrosweep keeps a backup of everything it removed, so you can restore it later. The backups are in %LOCALAPPDATA%\Ferrosweep\backups."
  Pop $0
  ${NSD_CreateCheckbox} 0 44u 100% 12u "Also delete Ferrosweep's backups"
  Pop $DeleteBackupsBox
  ${NSD_SetState} $DeleteBackupsBox $DeleteBackups
  nsDialogs::Show
FunctionEnd

Function un.OptionsPageLeave
  ${NSD_GetState} $DeleteBackupsBox $DeleteBackups
FunctionEnd

Section "Uninstall"
  SetShellVarContext all
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"

  Delete "$INSTDIR\ferrosweep.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR" ; only if empty

  DeleteRegKey HKLM "${UNINSTALL_KEY}"

  ; Backups live in the profile of whoever ran Ferrosweep: this user's.
  ${If} $DeleteBackups == ${BST_CHECKED}
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\Ferrosweep\backups"
    RMDir "$LOCALAPPDATA\Ferrosweep"
  ${EndIf}
SectionEnd
