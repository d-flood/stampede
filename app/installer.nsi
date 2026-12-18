Unicode true
RequestExecutionLevel user
Name "Stampede Work"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Stampede Work"
Icon "icons\icon.ico"
UninstallIcon "icons\icon.ico"
SetCompressor /SOLID lzma
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Stampede Work"
!define START "$SMPROGRAMS\Stampede Work.lnk"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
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
  IfSilent done
  Exec '"$INSTDIR\stampede-work.exe"'
  done:
SectionEnd

Section "Uninstall"
  ExecWait '"$INSTDIR\stampede.exe" desktop --uninstall' $0
  StrCmp $0 0 +2
  Abort "Could not uninstall the Stampede service."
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
