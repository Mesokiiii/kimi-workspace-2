; Kimi NSIS Hooks
; Восстанавливает оригинальный рабочий стол при удалении.
; Поддерживает оба места хранения данных:
;   - C:\Kimi               (старое, до миграции)
;   - $LOCALAPPDATA\Kimi    (текущее)

!macro NSIS_HOOK_PREUNINSTALL
    ; Читаем текущий путь Desktop из реестра.
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" "Desktop"

    ; Проверяем, начинается ли путь с C:\Kimi (legacy).
    StrCpy $1 $0 7
    StrCmp $1 "C:\Kimi" restore_default check_local

check_local:
    ; Проверяем, лежит ли путь внутри $LOCALAPPDATA\Kimi.
    StrLen $2 "$LOCALAPPDATA\Kimi"
    StrCpy $3 $0 $2
    StrCmp $3 "$LOCALAPPDATA\Kimi" restore_default skip_restore

restore_default:
    ; Возвращаем стандартный путь рабочего стола.
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" "Desktop" "$PROFILE\Desktop"
    System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0x1000, p 0, p 0)'

skip_restore:
    ; Создаём файл-инструкцию на реальном рабочем столе.
    ClearErrors
    FileOpen $4 "$PROFILE\Desktop\Kimi - ваши файлы.txt" w
    IfErrors skip_file

    FileWrite $4 "Kimi был удалён, но ваши файлы сохранены!$\r$\n"
    FileWrite $4 "$\r$\n"
    FileWrite $4 "Папки рабочих столов могут находиться по одному из путей:$\r$\n"
    FileWrite $4 "  $LOCALAPPDATA\Kimi\$\r$\n"
    FileWrite $4 "  C:\Kimi\               (если устанавливалась старая версия)$\r$\n"
    FileWrite $4 "$\r$\n"
    FileWrite $4 "Структура папок:$\r$\n"
    FileWrite $4 "  Kimi\Desktop1\ - Рабочий стол 1$\r$\n"
    FileWrite $4 "  Kimi\Desktop2\ - Рабочий стол 2$\r$\n"
    FileWrite $4 "  ... и т.д.$\r$\n"
    FileWrite $4 "$\r$\n"
    FileWrite $4 "Также рядом могут лежать резервные копии конфигурации:$\r$\n"
    FileWrite $4 "  kimi.json, kimi.json.bak1..bak3$\r$\n"
    FileWrite $4 "  hotkeys.json, hotkeys.json.bak1..bak3$\r$\n"
    FileWrite $4 "$\r$\n"
    FileWrite $4 "Вы можете:$\r$\n"
    FileWrite $4 "  - Скопировать нужные файлы на обычный рабочий стол$\r$\n"
    FileWrite $4 "  - Удалить указанные папки, если файлы больше не нужны$\r$\n"
    FileWrite $4 "  - Переустановить Kimi для продолжения работы$\r$\n"
    FileClose $4

skip_file:
!macroend
