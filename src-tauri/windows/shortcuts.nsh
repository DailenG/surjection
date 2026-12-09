; Surjection: tauri-bundler's includes/shortcuts.nsh (@tauri-apps/cli 2.13.0),
; Apache-2.0 OR MIT, Copyright (c) 2017 - Present Tauri Apps Contributors,
; included by windows/installer.nsi instead of the bundler's copy. One change:
; the Start menu shortcut logs "Start menu shortcut created" instead of NSIS's
; bare "Create shortcut: <path>", which reads as if the desktop shortcut the
; finish page offers already exists (#1, M28).
;
; Functions to create the start menu and desktop shortcuts,
; or to update them if they were created by an older version.
;
; These are functions and not macros, so including this file emits instructions
; reading `$AppStartMenuFolder`, `$WixUninstallKey`, `$UpdateMode`, `$NoShortcutMode`
; and `$OldMainBinaryName`, which is why `installer.nsi` includes it after those
; variables are declared, unlike the macro-only includes. NSIS only warns about
; variables it does not know yet, so including it any earlier would still compile
; but create the shortcuts in the wrong place.

; Whether an existing shortcut was migrated to the new main binary name
Var ShortcutMigrated

; Result of the `IsShortcutTarget` checks, 1 when the shortcut points at the given target
Var ShortcutTargetMatches

; Surjection: path of the Start menu shortcut, set once for both folder layouts
Var SurjectionStartMenuShortcut

Function CreateOrUpdateStartMenuShortcut
  ; We used to use product name as MAINBINARYNAME
  ; migrate old shortcuts to target the new MAINBINARYNAME
  StrCpy $ShortcutMigrated 0

  !insertmacro IsShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $ShortcutTargetMatches
  ${If} $ShortcutTargetMatches = 1
    !insertmacro SetShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $ShortcutMigrated 1
  ${EndIf}

  !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $ShortcutTargetMatches
  ${If} $ShortcutTargetMatches = 1
    !insertmacro SetShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $ShortcutMigrated 1
  ${EndIf}

  ${If} $ShortcutMigrated = 1
    Return
  ${EndIf}

  ; Skip creating shortcut if in update mode or no shortcut mode
  ; but always create if migrating from wix
  ${If} $WixUninstallKey == ""
    ${If} $UpdateMode = 1
    ${OrIf} $NoShortcutMode = 1
      Return
    ${EndIf}
  ${EndIf}

  ; Surjection: NSIS logs a bare "Create shortcut: <path>" here, which reads as
  ; if the desktop shortcut offered on the finish page already exists; log
  ; which shortcut this is instead.
  !if "${STARTMENUFOLDER}" != ""
    CreateDirectory "$SMPROGRAMS\$AppStartMenuFolder"
    StrCpy $SurjectionStartMenuShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
  !else
    StrCpy $SurjectionStartMenuShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !endif
  SetDetailsPrint none
  CreateShortcut "$SurjectionStartMenuShortcut" "$INSTDIR\${MAINBINARYNAME}.exe"
  SetDetailsPrint lastused
  !insertmacro SetLnkAppUserModelId "$SurjectionStartMenuShortcut"
  ${If} ${FileExists} "$SurjectionStartMenuShortcut"
    DetailPrint "${SURJECTION_STARTMENU_SHORTCUT_DONE}"
  ${EndIf}
FunctionEnd

Function CreateOrUpdateDesktopShortcut
  ; We used to use product name as MAINBINARYNAME
  ; migrate old shortcuts to target the new MAINBINARYNAME
  !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $ShortcutTargetMatches
  ${If} $ShortcutTargetMatches = 1
    !insertmacro SetShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Return
  ${EndIf}

  ; Skip creating shortcut if in update mode or no shortcut mode
  ; but always create if migrating from wix
  ${If} $WixUninstallKey == ""
    ${If} $UpdateMode = 1
    ${OrIf} $NoShortcutMode = 1
      Return
    ${EndIf}
  ${EndIf}

  CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
FunctionEnd
