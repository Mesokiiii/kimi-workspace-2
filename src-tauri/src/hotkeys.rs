//! Глобальные горячие клавиши для переключения рабочих столов

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::AppHandle;

use crate::config::kimi_dir;
use crate::storage;

const SETTINGS_FILE_NAME: &str = "hotkeys.json";

fn settings_path() -> PathBuf {
    kimi_dir().join(SETTINGS_FILE_NAME)
}

// ─────────────────────────────────────────────────────────────────────────────
// Data structures
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct HotkeySettings {
    #[serde(default)]
    pub version: u32,
    pub enabled: bool,
    pub modifier: String, // "alt", "ctrl+alt", "ctrl+shift"
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: true,
            // Дефолт более безопасный: Ctrl+Alt не конфликтует с Alt+цифрой в браузерах/IDE.
            modifier: "ctrl+alt".to_string(),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Settings persistence
// ─────────────────────────────────────────────────────────────────────────────

pub fn load_hotkey_settings() -> HotkeySettings {
    let path = settings_path();

    let mut s: HotkeySettings = storage::load_json(&path).unwrap_or_default();
    let mut dirty = false;

    if !matches!(s.modifier.as_str(), "alt" | "ctrl+alt" | "ctrl+shift") {
        s.modifier = "ctrl+alt".to_string();
        dirty = true;
    }
    if s.version == 0 {
        s.version = 1;
        dirty = true;
    }

    if dirty {
        let _ = save_hotkey_settings(&s);
    }
    s
}

fn save_hotkey_settings(settings: &HotkeySettings) -> Result<(), String> {
    storage::save_json(&settings_path(), settings)
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn get_hotkey_settings() -> Result<HotkeySettings, String> {
    Ok(load_hotkey_settings())
}

#[tauri::command]
pub async fn set_hotkey_settings(settings: HotkeySettings) -> Result<(), String> {
    save_hotkey_settings(&settings)?;
    
    #[cfg(windows)]
    hook::update_settings(&settings);
    
    Ok(())
}

#[tauri::command]
pub async fn toggle_hotkeys(enabled: bool) -> Result<(), String> {
    let mut settings = load_hotkey_settings();
    settings.enabled = enabled;
    save_hotkey_settings(&settings)?;
    
    #[cfg(windows)]
    hook::update_settings(&settings);
    
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Hook management
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(windows)]
pub fn start_hotkey_listener(app_handle: AppHandle, _running: Arc<AtomicBool>) {
    hook::start(app_handle);
}

#[cfg(not(windows))]
pub fn start_hotkey_listener(_app_handle: AppHandle, _running: Arc<AtomicBool>) {}

// ─────────────────────────────────────────────────────────────────────────────
// Windows keyboard hook
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(windows)]
mod hook {
    use super::{load_hotkey_settings, HotkeySettings};
    use std::sync::{Mutex, OnceLock};
    use tauri::{AppHandle, Emitter};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, SetWindowsHookExW, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
        WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    static APP_HANDLE: OnceLock<Mutex<Option<AppHandle>>> = OnceLock::new();
    static SETTINGS: OnceLock<Mutex<HotkeySettings>> = OnceLock::new();

    pub fn start(app_handle: AppHandle) {
        APP_HANDLE
            .get_or_init(|| Mutex::new(None))
            .lock()
            .map(|mut g| *g = Some(app_handle))
            .ok();

        SETTINGS
            .get_or_init(|| Mutex::new(HotkeySettings::default()))
            .lock()
            .map(|mut g| *g = load_hotkey_settings())
            .ok();

        std::thread::spawn(|| unsafe {
            if let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(hook);
            }
        });
    }

    pub fn update_settings(settings: &HotkeySettings) {
        SETTINGS
            .get_or_init(|| Mutex::new(HotkeySettings::default()))
            .lock()
            .map(|mut g| *g = settings.clone())
            .ok();
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // Безопасное правило: при code < 0 ОБЯЗАНЫ передать дальше без обработки.
        if code < 0 {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        // Защита от невалидного lparam (теоретически OS гарантирует non-null,
        // но платим один сравнение и сильно снижаем риск падения).
        if lparam.0 == 0 {
            return CallNextHookEx(None, code, wparam, lparam);
        }

        let kb = *(lparam.0 as *const KBDLLHOOKSTRUCT);
        let is_keydown = wparam.0 == WM_KEYDOWN as usize || wparam.0 == WM_SYSKEYDOWN as usize;

        if is_keydown && (0x31..=0x39).contains(&kb.vkCode) {
            if let Some(desktop_num) = try_handle_hotkey(&kb) {
                emit_switch_event(desktop_num);
                // ВАЖНО: не глотаем нажатие. Хук должен оставаться "пассивным наблюдателем",
                // чтобы Alt+1..9 продолжал работать в других приложениях.
            }
        }

        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe fn try_handle_hotkey(kb: &KBDLLHOOKSTRUCT) -> Option<i32> {
        let settings = SETTINGS
            .get()?
            .lock()
            .ok()?
            .clone();

        if !settings.enabled {
            return None;
        }

        let alt = (kb.flags.0 & 0x20) != 0 || is_key_pressed(0x12);
        let ctrl = is_key_pressed(0x11);
        let shift = is_key_pressed(0x10);

        let modifier_match = match settings.modifier.as_str() {
            "ctrl+alt" => ctrl && alt && !shift,
            "ctrl+shift" => ctrl && shift && !alt,
            _ => alt && !ctrl && !shift,
        };

        if modifier_match {
            Some((kb.vkCode - 0x30) as i32)
        } else {
            None
        }
    }

    unsafe fn is_key_pressed(vk: i32) -> bool {
        (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }

    fn emit_switch_event(desktop_num: i32) {
        // Клонируем AppHandle под mutex'ом и СРАЗУ отпускаем lock —
        // emit() может занимать время, и мы не должны блокировать другие
        // потенциальные пользователи APP_HANDLE.
        let handle = APP_HANDLE
            .get()
            .and_then(|m| m.lock().ok().and_then(|g| g.clone()));

        if let Some(app) = handle {
            let _ = app.emit("hotkey-switch-desktop", desktop_num);
        }
    }
}
