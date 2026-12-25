VIAddVersionKey "CompanyName" "PaperClient"

; Reste vom Selbst-Update
!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\${MAINBINARYNAME}.old.exe"
  Delete "$INSTDIR\${MAINBINARYNAME}.new.exe"
  Delete "$INSTDIR\${MAINBINARYNAME}.new.exe.part"
!macroend

; Tauri lässt sonst den Browser-Speicher und den gemerkten Ordner zurück
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
    ; Der Browser braucht nach dem Schließen einen Moment
    ${If} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\*.*"
      Sleep 2000
      RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
    ${EndIf}
    ${If} ${Silent}
      RMDir /r "$APPDATA\${BUNDLEID}"
    ${EndIf}
    DeleteRegKey HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
  ${EndIf}
!macroend
