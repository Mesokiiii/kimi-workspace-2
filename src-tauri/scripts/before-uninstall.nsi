; Восстанавливаем оригинальный рабочий стол перед удалением Kimi.
; Учитываем оба возможных хранилища: C:\Kimi (legacy) и $LOCALAPPDATA\Kimi.

ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" "Desktop"

; legacy?
StrCpy $1 $0 7
StrCmp $1 "C:\Kimi" do_restore check_local

check_local:
StrLen $2 "$LOCALAPPDATA\Kimi"
StrCpy $3 $0 $2
StrCmp $3 "$LOCALAPPDATA\Kimi" do_restore skip_restore

do_restore:
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" "Desktop" "$PROFILE\Desktop"
    System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0, p 0, p 0)'

skip_restore:
