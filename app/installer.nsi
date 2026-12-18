Unicode true
RequestExecutionLevel user
Name "Stampede Work"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Stampede Work"
Icon "icons\icon.ico"
UninstallIcon "icons\icon.ico"
SetCompressor /SOLID lzma
!include "FileFunc.nsh"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Stampede Work"
!define START "$SMPROGRAMS\Stampede Work.lnk"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
  StrCpy $2 50
  waiting:
  System::Call 'kernel32::OpenEventW(i 0x100000, i 0, w "Local\com.stampede.work.open") p.r3'
  StrCmp $3 0 ready
  System::Call 'kernel32::CloseHandle(p r3)'
  Sleep 100
  IntOp $2 $2 - 1
  StrCmp $2 0 0 waiting
  MessageBox MB_OK "Quit Stampede Work before installing." /SD IDOK
  Abort
  ready:
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "target\installer\stampede-work.exe"
  File "target\installer\stampede.exe"
  File "target\installer\conpty.dll"
  File "target\installer\OpenConsole.exe"
  File "target\installer\ConPTY-LICENSE.txt"
  File "icons\icon.ico"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "${START}" "$INSTDIR\stampede-work.exe" "" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Stampede Work"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/RESTART" $1
  IfErrors +3
  Exec '"$INSTDIR\stampede-work.exe" --login'
  Goto done
  IfSilent done
  Exec '"$INSTDIR\stampede-work.exe"'
  done:
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\stampede-work.exe"
  IfFileExists "$INSTDIR\stampede-work.exe" 0 +2
  Abort "Quit Stampede Work before uninstalling."
  Delete "$INSTDIR\stampede-work-update.exe"
  Delete "$INSTDIR\stampede.exe"
  Delete "$INSTDIR\conpty.dll"
  Delete "$INSTDIR\OpenConsole.exe"
  Delete "$INSTDIR\ConPTY-LICENSE.txt"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\uninstall.exe"
  Delete "${START}"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Stampede Work"
SectionEnd
