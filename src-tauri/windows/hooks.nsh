; Gamefa PC 0.1.38 (owner 2026-11-24: "after uninstalling Windows too, exactly the same: everything deleted, a complete
; clean-up"): everything the app made for this user goes with it - its settings and data (the packs, the key, the
; remote program, the dub's voices, downloaded updates: %APPDATA%\com.gamefa.pc), the window's own data
; (%LOCALAPPDATA%\com.gamefa.pc), the translation memory (Documents\Gamefa) and its pictures (Pictures\Gamefa), and
; the installer's own registry keys. Never when an update reinstalls (/UPDATE). A file still in use goes at the next
; restart (/REBOOTOK). Folders by ${PRODUCTNAME} (2026-12-04): «Gamefa Test» deletes only its own, never Gamefa's.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r /REBOOTOK "$APPDATA\${BUNDLEID}"
    RMDir /r /REBOOTOK "$LOCALAPPDATA\${BUNDLEID}"
    RMDir /r /REBOOTOK "$DOCUMENTS\${PRODUCTNAME}"
    RMDir /r /REBOOTOK "$PICTURES\${PRODUCTNAME}"
    DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty SHCTX "${MANUKEY}"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
  ${EndIf}
!macroend

; F141 (2026-12-07): gamefa-chiaki is in the installer ($INSTDIR\chiaki): one still running from here is closed first,
; else its files can't be replaced by an update. Only this install's own, never another chiaki-ng.
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec `powershell -NoProfile -NonInteractive -Command "Get-Process chiaki -ErrorAction SilentlyContinue | Where-Object { $$_.Path -like '$INSTDIR\chiaki\*' } | Stop-Process -Force"`
!macroend
