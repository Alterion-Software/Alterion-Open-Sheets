; Alterion Open Sheets - Windows installer
;
; Built with NSIS, which also runs on Linux (makensis), so the installer can be
; produced from the same machine that cross-compiles the binaries.
;
;   makensis -DVERSION=0.1.0-alpha -DFILEVERSION=0.1.0.0 installer.nsi
;
; # Who it is installed for
;
; One account by default, under %LOCALAPPDATA%\Programs, which is where Chrome,
; VS Code and Discord put themselves and for the same reason: an application
; that updates itself has to live somewhere the account can write. Program
; Files does not, and an update that has to ask for administrator rights is an
; update that cannot happen while nobody is there to answer.
;
; Installing for everyone on the machine is still offered. Choosing it moves
; four things at once, and they have to move together or the uninstaller will
; not find what the installer wrote:
;
;   install directory   %LOCALAPPDATA%\Programs   ->  Program Files
;   registry hive       HKCU                      ->  HKLM
;   shortcuts           this account's            ->  every account's
;   rights              none                      ->  administrator
;
; SetShellVarContext moves three of those in one go: it decides what $SMPROGRAMS
; and $DESKTOP mean, and it decides which hive SHCTX writes to. Every registry
; write below goes through SHCTX for exactly that reason.
;
; # Every key is this product's own
;
; The settings key, the uninstall entry and every ProgID say Open Sheets. A
; sibling product once reused another's uninstall key, and installing one then
; replaced the other's entry in Add or Remove Programs. Nothing here is shared
; with Alterion Open Docs or Alterion Open Project except the "Software\Alterion"
; parent, which is removed only when empty.
;
; # File types are offered, not taken
;
; Each spreadsheet extension gets a ProgID of this product's own and is listed
; under the extension's OpenWithProgids, and the application is described under
; Capabilities and RegisteredApplications so it shows in Windows' Default Apps
; settings. The extension's own default value is never written: Windows keeps
; whatever the person already uses, and this appears under "Open with" beside
; it. Choosing it as the default is done in Settings, Apps, Default apps, or
; through "Open with", "Choose another app", "Always".
;
; # Replacing a copy that is running
;
; Windows will not let a running executable be deleted or written over. It will
; let it be renamed: the process keeps its handle to the file under the new
; name, and the old name is free for the new binary. So this waits for the
; running copy to let go, renames what is there aside, writes the new one into
; the freed name, and clears the old one afterwards. If the install fails
; between those steps, .onInstFailed puts the previous version back.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"
!include "nsDialogs.nsh"

!ifndef VERSION
  !define VERSION "0.1.0-alpha"
!endif

; The display version can carry a pre-release suffix; this one cannot, because
; a Windows version resource is four numbers and nothing else.
!ifndef FILEVERSION
  !define FILEVERSION "0.1.0.0"
!endif

!define APPNAME    "Alterion Open Sheets"
!define COMPANY    "Alterion"
!define PRODUCT    "Open Sheets"
; The application itself, and the splash that checks for an update and then
; starts it. Shortcuts and file types start the launcher.
!define EXENAME    "alterion-open-sheets.exe"
!define LAUNCHER   "alterion-sheets-launcher.exe"
!define APPKEY     "Software\${COMPANY}\${PRODUCT}"
!define REGKEY     "Software\Microsoft\Windows\CurrentVersion\Uninstall\AlterionOpenSheets"
!define CAPKEY     "${APPKEY}\Capabilities"
!define PROGPREFIX "AlterionOpenSheets"

; How long to wait for a copy that is running to close before giving up, in
; quarter seconds.
!define WAITTRIES  60

Name "${APPNAME} ${VERSION}"
OutFile "dist\AlterionOpenSheets-${VERSION}-setup.exe"

InstallDir "$LOCALAPPDATA\Programs\${APPNAME}"
InstallDirRegKey HKCU "${APPKEY}" "InstallDir"

; Nothing here needs administrator rights unless somebody asks for a machine
; wide install, and asking for rights that are not needed is how a background
; update becomes impossible.
RequestExecutionLevel user
SetCompressor /SOLID lzma

VIProductVersion "${FILEVERSION}"
VIAddVersionKey "ProductName"     "${APPNAME}"
VIAddVersionKey "CompanyName"     "${COMPANY}"
VIAddVersionKey "FileDescription" "${APPNAME} installer"
VIAddVersionKey "FileVersion"     "${VERSION}"
VIAddVersionKey "LegalCopyright"  "Apache 2.0 licensed"

; "user" or "machine". Everything that differs between the two reads this.
Var Scope
Var HereForMe
Var HereForEveryone
Var Relaunched
Var Dialog
Var RadioMe
Var RadioEveryone

!define MUI_ABORTWARNING
!define MUI_ICON   "app.ico"
!define MUI_UNICON "app.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${LAUNCHER}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APPNAME}"

!insertmacro MUI_PAGE_LICENSE "LICENSE.txt"
Page custom ScopePage ScopePageLeave
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ---------------------------------------------------------------- the scope

; Whether HKLM can actually be written. Group membership is not the same
; question: with RequestExecutionLevel user an administrator's process is not
; elevated and the write still fails. So it is tried rather than inferred.
!macro MachineRights un
Function ${un}HasMachineRights
  ClearErrors
  WriteRegStr HKLM "Software\${COMPANY}" "WriteProbe" "1"
  ${If} ${Errors}
    StrCpy $0 "no"
  ${Else}
    DeleteRegValue HKLM "Software\${COMPANY}" "WriteProbe"
    DeleteRegKey /ifempty HKLM "Software\${COMPANY}"
    StrCpy $0 "yes"
  ${EndIf}
FunctionEnd
!macroend
!insertmacro MachineRights ""
!insertmacro MachineRights "un."

Function ApplyScope
  ${If} $Scope == "machine"
    SetShellVarContext all
    ${If} $HereForEveryone != ""
      StrCpy $INSTDIR "$HereForEveryone"
    ${Else}
      StrCpy $INSTDIR "$PROGRAMFILES64\${COMPANY}\${APPNAME}"
    ${EndIf}
  ${Else}
    SetShellVarContext current
    ${If} $HereForMe != ""
      StrCpy $INSTDIR "$HereForMe"
    ${Else}
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${APPNAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd

; Machine wide needs administrator rights. Getting them means starting this
; installer again through the shell, which is the only thing that can raise the
; prompt, and letting this copy stop.
Function RequireMachineRights
  ${If} $Scope != "machine"
    Return
  ${EndIf}
  Call HasMachineRights
  ${If} $0 == "yes"
    Return
  ${EndIf}
  ${If} ${Silent}
    ; A silent run is an update happening by itself, with nobody there to
    ; answer a prompt. It stops without changing anything.
    SetErrorLevel 2
    Quit
  ${EndIf}
  ClearErrors
  ExecShell "runas" "$EXEPATH" "/machine"
  ${If} ${Errors}
    MessageBox MB_ICONSTOP|MB_OK \
      "Installing ${APPNAME} for everyone on this machine needs administrator \
       rights, and they were not granted.$\r$\n$\r$\n\
       Nothing has been changed. Running this installer again and choosing \
       $\"Just me$\" needs no such rights."
  ${EndIf}
  Quit
FunctionEnd

Function ScopePage
  ${If} $Relaunched == "yes"
    Abort
  ${EndIf}

  !insertmacro MUI_HEADER_TEXT "Install for" "Choose who this copy of ${APPNAME} is for."
  nsDialogs::Create 1018
  Pop $Dialog
  ${If} $Dialog == error
    Abort
  ${EndIf}

  ${NSD_CreateRadioButton} 0 0u 100% 12u "Just me"
  Pop $RadioMe
  ${NSD_CreateLabel} 14u 14u 96% 26u \
    "Installed under this account's own files. Needs no administrator rights, \
     now or later, which is what lets ${APPNAME} update itself."
  Pop $0

  ${NSD_CreateRadioButton} 0 46u 100% 12u "Everyone on this machine"
  Pop $RadioEveryone
  ${NSD_CreateLabel} 14u 60u 96% 26u \
    "Installed under Program Files, for every account. Needs administrator \
     rights to install, and again for every update."
  Pop $0

  ${If} $HereForEveryone != ""
    ${NSD_CreateLabel} 0 94u 100% 26u \
      "There is already an installation for everyone on this machine, at \
       $HereForEveryone. Updating that one is what happens by default, and it \
       needs administrator rights."
    Pop $0
  ${EndIf}

  ${If} $Scope == "machine"
    ${NSD_Check} $RadioEveryone
  ${Else}
    ${NSD_Check} $RadioMe
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function ScopePageLeave
  ${NSD_GetState} $RadioEveryone $0
  ${If} $0 == ${BST_CHECKED}
    StrCpy $Scope "machine"
  ${Else}
    StrCpy $Scope "user"
  ${EndIf}
  Call ApplyScope
  Call RequireMachineRights
FunctionEnd

; --------------------------------------------------------------- installing

; Wait for a running copy of one executable to let go of it. Opening the file
; for writing is the probe: Windows shares a running image for reading only, so
; this fails exactly while it runs. Nothing has been changed when it gives up.
!macro WaitFor exe
  StrCpy $R7 "${exe}"
  Call WaitForTheRunningCopy
!macroend

Function WaitForTheRunningCopy
  IfFileExists "$INSTDIR\$R7" 0 gone

  StrCpy $R9 0
  again:
    ClearErrors
    FileOpen $R8 "$INSTDIR\$R7" a
    ${IfNot} ${Errors}
      FileClose $R8
      Goto gone
    ${EndIf}
    Sleep 250
    IntOp $R9 $R9 + 1
    ${If} $R9 < ${WAITTRIES}
      Goto again
    ${EndIf}

  ${If} ${Silent}
    SetErrorLevel 3
    Quit
  ${EndIf}
  MessageBox MB_ICONSTOP|MB_OK \
    "${APPNAME} is still running, and Windows will not let a program that is \
     running be replaced.$\r$\n$\r$\n\
     Nothing has been changed. Close it and run this installer again."
  Abort

  gone:
FunctionEnd

; Move an executable aside so its name is free, even if something still holds
; it open. .onInstFailed renames it back if the new one never lands.
!macro SetAside exe
  Delete "$INSTDIR\${exe}.old"
  ClearErrors
  Rename "$INSTDIR\${exe}" "$INSTDIR\${exe}.old"
  ClearErrors
!macroend

; One spreadsheet type, offered and not taken. The ProgID is this product's
; own; the extension only gains an OpenWithProgids entry pointing at it, and
; the Capabilities list tells Default Apps about it. The extension's default
; value, which is what decides a double click, is left as it was.
!macro OfferType ext progid description
  WriteRegStr SHCTX "Software\Classes\${progid}" "" "${description}"
  WriteRegStr SHCTX "Software\Classes\${progid}\DefaultIcon" "" "$INSTDIR\document.ico,0"
  WriteRegStr SHCTX "Software\Classes\${progid}\shell\open\command" "" '"$INSTDIR\${LAUNCHER}" "%1"'
  WriteRegStr SHCTX "Software\Classes\${ext}\OpenWithProgids" "${progid}" ""
  WriteRegStr SHCTX "${CAPKEY}\FileAssociations" "${ext}" "${progid}"
  WriteRegStr SHCTX "Software\Classes\Applications\${LAUNCHER}\SupportedTypes" "${ext}" ""
!macroend

; Only this product's own value comes out of the extension's key. No
; DeleteRegKey /ifempty on it: that tests for subkeys, not values, and would
; take the person's chosen default and every other application's
; OpenWithProgids entry with it.
!macro WithdrawType ext progid
  DeleteRegValue SHCTX "Software\Classes\${ext}\OpenWithProgids" "${progid}"
  DeleteRegKey SHCTX "Software\Classes\${progid}"
!macroend

Section "${APPNAME} (required)" SecCore
  SectionIn RO

  !insertmacro WaitFor "${EXENAME}"
  !insertmacro WaitFor "${LAUNCHER}"
  SetOutPath "$INSTDIR"

  !insertmacro SetAside "${EXENAME}"
  !insertmacro SetAside "${LAUNCHER}"

  File "${EXENAME}"
  File "${LAUNCHER}"
  File "LICENSE.txt"
  File "README.md"
  File "app.ico"
  File "document.ico"

  ; Present only when the build script found them: a MinGW built binary can
  ; need a few runtime libraries beside it.
  File /nonfatal "*.dll"

  ; Best effort: something may still be holding them, and the application
  ; sweeps them the next time it starts.
  Delete "$INSTDIR\${EXENAME}.old"
  Delete "$INSTDIR\${LAUNCHER}.old"

  WriteRegStr SHCTX "${APPKEY}" "InstallDir" "$INSTDIR"
  WriteRegStr SHCTX "${APPKEY}" "Version" "${VERSION}"
  WriteRegStr SHCTX "${APPKEY}" "Scope" "$Scope"

  Call RecordChoices

  ; Add or Remove Programs, in the same hive as everything else.
  WriteRegStr   SHCTX "${REGKEY}" "DisplayName"     "${APPNAME}"
  WriteRegStr   SHCTX "${REGKEY}" "DisplayVersion"  "${VERSION}"
  WriteRegStr   SHCTX "${REGKEY}" "Publisher"       "${COMPANY}"
  WriteRegStr   SHCTX "${REGKEY}" "DisplayIcon"     "$INSTDIR\${EXENAME}"
  WriteRegStr   SHCTX "${REGKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr   SHCTX "${REGKEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD SHCTX "${REGKEY}" "NoModify" 1
  WriteRegDWORD SHCTX "${REGKEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${REGKEY}" "EstimatedSize" "$0"

  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Start Menu shortcut" SecStartMenu
  CreateDirectory "$SMPROGRAMS\${COMPANY}"
  CreateShortcut "$SMPROGRAMS\${COMPANY}\${APPNAME}.lnk" "$INSTDIR\${LAUNCHER}" "" "$INSTDIR\app.ico"
SectionEnd

Section "Desktop shortcut" SecDesktop
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${LAUNCHER}" "" "$INSTDIR\app.ico"
SectionEnd

Section "List under Open with for spreadsheets" SecAssoc
  WriteRegStr SHCTX "${CAPKEY}" "ApplicationName" "${APPNAME}"
  WriteRegStr SHCTX "${CAPKEY}" "ApplicationDescription" \
    "A free spreadsheet that reads and writes Excel workbooks."
  WriteRegStr SHCTX "${CAPKEY}" "ApplicationIcon" "$INSTDIR\app.ico,0"

  !insertmacro OfferType ".xlsx" "${PROGPREFIX}.xlsx" "Excel Workbook"
  !insertmacro OfferType ".xls"  "${PROGPREFIX}.xls"  "Excel 97-2003 Workbook"
  !insertmacro OfferType ".ods"  "${PROGPREFIX}.ods"  "OpenDocument Spreadsheet"
  !insertmacro OfferType ".csv"  "${PROGPREFIX}.csv"  "Comma Separated Values"
  !insertmacro OfferType ".tsv"  "${PROGPREFIX}.tsv"  "Tab Separated Values"

  WriteRegStr SHCTX "Software\Classes\Applications\${LAUNCHER}" "FriendlyAppName" "${APPNAME}"
  WriteRegStr SHCTX "Software\Classes\Applications\${LAUNCHER}\shell\open\command" "" '"$INSTDIR\${LAUNCHER}" "%1"'
  WriteRegStr SHCTX "Software\RegisteredApplications" "${APPNAME}" "${CAPKEY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

; Below the sections on purpose: a section's index is a define the Section
; statement creates, so nothing above them can name one.
Function RecordChoices
  ${If} ${SectionIsSelected} ${SecStartMenu}
    WriteRegDWORD SHCTX "${APPKEY}" "Shortcut.StartMenu" 1
  ${Else}
    WriteRegDWORD SHCTX "${APPKEY}" "Shortcut.StartMenu" 0
  ${EndIf}
  ${If} ${SectionIsSelected} ${SecDesktop}
    WriteRegDWORD SHCTX "${APPKEY}" "Shortcut.Desktop" 1
  ${Else}
    WriteRegDWORD SHCTX "${APPKEY}" "Shortcut.Desktop" 0
  ${EndIf}
  ${If} ${SectionIsSelected} ${SecAssoc}
    WriteRegDWORD SHCTX "${APPKEY}" "Register.Files" 1
  ${Else}
    WriteRegDWORD SHCTX "${APPKEY}" "Register.Files" 0
  ${EndIf}
FunctionEnd

; Put back what was chosen last time, so an update does not quietly bring back
; a shortcut somebody removed.
!macro RestoreChoice value section
  ClearErrors
  ReadRegDWORD $0 SHCTX "${APPKEY}" "${value}"
  ${IfNot} ${Errors}
  ${AndIf} $0 == 0
    !insertmacro UnselectSection ${section}
  ${EndIf}
!macroend

Function .onInit
  ReadRegStr $HereForMe HKCU "${APPKEY}" "InstallDir"
  ReadRegStr $HereForEveryone HKLM "${APPKEY}" "InstallDir"

  StrCpy $Scope "user"
  StrCpy $Relaunched "no"

  ; An installation that is already here is updated where it is.
  ${If} $HereForMe == ""
  ${AndIf} $HereForEveryone != ""
    StrCpy $Scope "machine"
  ${EndIf}

  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/machine" $R1
  ${IfNot} ${Errors}
    StrCpy $Scope "machine"
    StrCpy $Relaunched "yes"
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/user" $R1
  ${IfNot} ${Errors}
    StrCpy $Scope "user"
    StrCpy $Relaunched "yes"
  ${EndIf}

  Call ApplyScope

  !insertmacro RestoreChoice "Shortcut.StartMenu" ${SecStartMenu}
  !insertmacro RestoreChoice "Shortcut.Desktop" ${SecDesktop}
  !insertmacro RestoreChoice "Register.Files" ${SecAssoc}

  ${If} ${Silent}
  ${OrIf} $Relaunched == "yes"
    Call RequireMachineRights
  ${EndIf}
FunctionEnd

; The previous version goes back under its own name if the new one never
; landed.
!macro PutBack exe
  IfFileExists "$INSTDIR\${exe}" +3
  IfFileExists "$INSTDIR\${exe}.old" 0 +2
  Rename "$INSTDIR\${exe}.old" "$INSTDIR\${exe}"
!macroend

Function .onInstFailed
  !insertmacro PutBack "${EXENAME}"
  !insertmacro PutBack "${LAUNCHER}"
FunctionEnd

Function .onInstSuccess
  ; A silent install is an update the application asked for and then closed
  ; itself to let happen, so it puts the application back. The application
  ; directly, not the launcher: the launcher would only check for the update
  ; that has just been installed.
  ${If} ${Silent}
    Exec '"$INSTDIR\${EXENAME}"'
  ${EndIf}
FunctionEnd

LangString DESC_SecCore      ${LANG_ENGLISH} "The application itself."
LangString DESC_SecStartMenu ${LANG_ENGLISH} "Add ${APPNAME} to the Start menu."
LangString DESC_SecDesktop   ${LANG_ENGLISH} "Put a shortcut on the desktop."
LangString DESC_SecAssoc     ${LANG_ENGLISH} "Offer ${APPNAME} under Open with for .xlsx, .xls, .ods, .csv and .tsv. Your current default is kept."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore}      $(DESC_SecCore)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} $(DESC_SecStartMenu)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop}   $(DESC_SecDesktop)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssoc}     $(DESC_SecAssoc)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ------------------------------------------------------------- uninstalling

Function un.onInit
  StrCpy $Scope "user"
  SetShellVarContext current

  ReadRegStr $0 HKLM "${APPKEY}" "InstallDir"
  ${If} $0 != ""
  ${AndIf} $0 == "$INSTDIR"
    StrCpy $Scope "machine"
    SetShellVarContext all
    Call un.RequireMachineRights
  ${EndIf}
FunctionEnd

Function un.RequireMachineRights
  Call un.HasMachineRights
  ${If} $0 == "yes"
    Return
  ${EndIf}
  ClearErrors
  ExecShell "runas" "$INSTDIR\uninstall.exe"
  ${If} ${Errors}
    MessageBox MB_ICONSTOP|MB_OK \
      "Removing an installation that is for everyone on this machine needs \
       administrator rights, and they were not granted.$\r$\n$\r$\n\
       Nothing has been removed."
  ${EndIf}
  Quit
FunctionEnd

Section "Uninstall"
  Delete "$INSTDIR\${EXENAME}"
  Delete "$INSTDIR\${EXENAME}.old"
  Delete "$INSTDIR\${LAUNCHER}"
  Delete "$INSTDIR\${LAUNCHER}.old"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\app.ico"
  Delete "$INSTDIR\document.ico"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\*.dll"
  RMDir "$INSTDIR"
  ${If} $Scope == "machine"
    RMDir "$PROGRAMFILES64\${COMPANY}"
  ${EndIf}

  Delete "$SMPROGRAMS\${COMPANY}\${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${COMPANY}"
  Delete "$DESKTOP\${APPNAME}.lnk"

  !insertmacro WithdrawType ".xlsx" "${PROGPREFIX}.xlsx"
  !insertmacro WithdrawType ".xls"  "${PROGPREFIX}.xls"
  !insertmacro WithdrawType ".ods"  "${PROGPREFIX}.ods"
  !insertmacro WithdrawType ".csv"  "${PROGPREFIX}.csv"
  !insertmacro WithdrawType ".tsv"  "${PROGPREFIX}.tsv"
  DeleteRegKey SHCTX "Software\Classes\Applications\${LAUNCHER}"
  DeleteRegValue SHCTX "Software\RegisteredApplications" "${APPNAME}"

  DeleteRegKey SHCTX "${REGKEY}"
  DeleteRegKey SHCTX "${APPKEY}"
  DeleteRegKey /ifempty SHCTX "Software\${COMPANY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd
