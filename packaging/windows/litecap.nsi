; LiteCap installer.
;
; Per-user, into %LOCALAPPDATA%\Programs\LiteCap. Not Program Files, and this
; is not a style choice: LiteCap updates itself by renaming its own executable
; and writing the replacement beside it, which a directory owned by the
; Administrators group would refuse. A per-user install also means no UAC
; prompt for a screenshot tool, which is the right trade for something that
; asks for no privileges at runtime.

Unicode true
ManifestDPIAware true

!define APP        "LiteCap"
!define COMPANY    "LiteCap"
!define EXE        "litecap.exe"
!define HOSTCLASS  "SnapHostWindow"
!define UNINSTKEY  "Software\Microsoft\Windows\CurrentVersion\Uninstall\LiteCap"
!define RUNKEY     "Software\Microsoft\Windows\CurrentVersion\Run"

!ifndef VERSION
  !define VERSION "0.0.0"
!endif

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "Software\${APP}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails hide
ShowUninstDetails hide

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES

!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start LiteCap"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; The installer ships in English only. Its three screens are a directory, a
; progress bar and a Finish button; the application itself picks up the
; system's language on first run, which is the part that matters.
!insertmacro MUI_LANGUAGE "English"

; Ask a running copy to quit, then wait for it to actually let go of its own
; executable -- Windows will not replace or delete a file that is mapped into
; a live process, and an installer that skips this leaves a half-updated
; directory behind while reporting success.
;
; Polite first: a registered message the app answers by quitting. Then, if it
; has not gone after a few seconds, taskkill. LiteCap holds nothing unsaved,
; so the forceful path costs the user nothing; being unable to uninstall does.
!macro CloseRunning un
Function ${un}CloseRunning
  System::Call 'user32::RegisterWindowMessageW(w "LiteCap.Quit") i .r1'
  ; Broadcast rather than hunt for the window. `FindWindow` matches a class
  ; by atom and the app's class is private to its own process, so looking it
  ; up from here is not dependable -- measured: it returns null for a window
  ; that is demonstrably there. A registered message id is unique across the
  ; session, so a broadcast reaches LiteCap and is noise to everyone else.
  IntCmp $1 0 force
  System::Call 'user32::PostMessageW(i 0xFFFF, i r1, i 0, i 0)'
  Sleep 2500

  force:
    ; Unconditional: harmless if it has already gone, and being unable to
    ; uninstall because one process would not answer is not an acceptable
    ; outcome. LiteCap holds nothing unsaved.
    nsExec::Exec 'taskkill /F /IM ${EXE}'
    Pop $3
    Sleep 1000
FunctionEnd
!macroend
!insertmacro CloseRunning ""
!insertmacro CloseRunning "un."

Section "Install"
  Call CloseRunning

  SetOutPath "$INSTDIR"
  File "/oname=${EXE}" "${SOURCE_EXE}"

  WriteRegStr HKCU "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortCut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}"

  ; Registered per user, so it lands in Settings > Apps without elevation.
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayName"     "${APP}"
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayVersion"  "${VERSION}"
  WriteRegStr   HKCU "${UNINSTKEY}" "Publisher"       "${COMPANY}"
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayIcon"     "$INSTDIR\${EXE}"
  WriteRegStr   HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr   HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr   HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr   HKCU "${UNINSTKEY}" "URLInfoAbout"    "https://litecap.app/"
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  Call un.CloseRunning

  ; /REBOOTOK on the executable only: if something still has it open after
  ; the step above, saying so at the end beats leaving a directory that looks
  ; like a failed uninstall.
  Delete /REBOOTOK "$INSTDIR\${EXE}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /REBOOTOK "$INSTDIR"

  Delete "$SMPROGRAMS\${APP}.lnk"

  ; The startup entry is ours; leaving it would point at a deleted file and
  ; make Windows complain at every login.
  DeleteRegValue HKCU "${RUNKEY}" "${APP}"

  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey /ifempty HKCU "Software\${APP}"

  ; Settings are deliberately left alone: an uninstall that is really an
  ; upgrade should not throw away the user's hotkey. They are one small text
  ; file under %APPDATA%\LiteCap, and the app documents where.
SectionEnd
