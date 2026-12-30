; The 1.x supervisor waits for shutdown and relaunches the original executable.
Unicode true
Name "OpenBitFun 1.x to 2.0.0 Preview 2"
OutFile "OpenBitFun-Desktop-2.0.0-preview.2-windows-x64-from-v1.exe"
RequestExecutionLevel user
SilentInstall silent
SetCompress off
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenBitFun"

Section
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} "$0" "/UPDATE" $1
  IfErrors invalid
  IfFileExists "$INSTDIR\openbitfun-desktop.exe" 0 invalid
  GetDLLVersion "$INSTDIR\openbitfun-desktop.exe" $2 $3
  IfErrors invalid
  IntOp $2 $2 >> 16
  IntCmp $2 1 install invalid invalid
  install:
  ; Keep user installs per-user, including when the user is an administrator.
  StrCpy $5 "/CURRENTUSER"
  SetRegView 64
  ReadRegStr $6 HKLM "${UNINSTALL}" "InstallLocation"
  ${If} $6 == '$\"$INSTDIR$\"'
  ${OrIf} $6 == "$INSTDIR"
    StrCpy $5 "/ALLUSERS"
  ${ElseIf} $INSTDIR == "$PROGRAMFILES64\OpenBitFun"
    StrCpy $5 "/ALLUSERS"
  ${EndIf}
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=preview.exe "OpenBitFun-Desktop-2.0.0-preview.2-windows-x64.exe"
  ClearErrors
  ExecWait '"$PLUGINSDIR\preview.exe" /SP- $5 /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="$INSTDIR"' $4
  IfErrors invalid
  IntCmp $4 0 verify failed failed
  verify:
  IfFileExists "$INSTDIR\openbitfun-desktop.exe" 0 invalid
  IfFileExists "$INSTDIR\openbitfun-package.json" 0 invalid
  IfFileExists "$INSTDIR\nsh\bundle.nshc" 0 invalid
  IfFileExists "$INSTDIR\unins*.dat" 0 invalid
  ; Keep the old uninstall record for recovery, but hide a duplicate entry
  ; only for the exact directory that now has an Inno uninstaller.
  ${If} $5 == "/ALLUSERS"
    SetShellVarContext all
  ${EndIf}
  ReadRegStr $6 SHCTX "${UNINSTALL}" "InstallLocation"
  ${If} $6 == '$\"$INSTDIR$\"'
  ${OrIf} $6 == "$INSTDIR"
    WriteRegDWORD SHCTX "${UNINSTALL}" "SystemComponent" 1
  ${EndIf}
  SetErrorLevel 0
  Quit
  failed:
  SetErrorLevel $4
  Quit
  invalid:
  SetErrorLevel 87
  Quit
SectionEnd
