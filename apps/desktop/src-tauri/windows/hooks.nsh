; AI assistants keep dandipost-mcp.exe running, and Windows doesn't let an
; installer overwrite a running program. It does let it be renamed: the old one
; goes on under another name until the assistant closes it, and the next install
; deletes it.

!macro MoveRunningAside name
  ${If} ${FileExists} "$INSTDIR\${name}.exe"
    System::Call 'kernel32::GetTickCount() i .r9'
    Rename "$INSTDIR\${name}.exe" "$INSTDIR\${name}-$9.old"
  ${EndIf}
!macroend

!macro MovePrograms
  Push $9
  Delete "$INSTDIR\*.old"
  !insertmacro MoveRunningAside "dandipost"
  !insertmacro MoveRunningAside "dandipost-mcp"
  ClearErrors
  Pop $9
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro MovePrograms
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Those that weren't running.
  Delete "$INSTDIR\*.old"
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro MovePrograms
  Delete "$INSTDIR\*.old"
  ClearErrors
!macroend
