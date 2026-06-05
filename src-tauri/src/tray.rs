//! System Tray

use tauri::{
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

// ─────────────────────────────────────────────────────────────────────────────
// Setup
// ─────────────────────────────────────────────────────────────────────────────

pub fn setup_system_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let _tray = TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("Kimi")
        .on_tray_icon_event(handle_tray_event)
        .build(app)?;

    setup_tray_window_blur(app);
    Ok(())
}

fn handle_tray_event(tray: &tauri::tray::TrayIcon, event: TrayIconEvent) {
    let TrayIconEvent::Click { button, button_state: MouseButtonState::Up, position, .. } = event else {
        return;
    };

    let app = tray.app_handle();

    // Скрываем меню если оно открыто
    if let Some(tray_window) = app.get_webview_window("tray-menu") {
        if tray_window.is_visible().unwrap_or(false) {
            let _ = tray_window.hide();
            return;
        }
    }

    match button {
        MouseButton::Left => show_main(app),
        MouseButton::Right => show_tray_menu(app, position),
        _ => {}
    }
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn show_tray_menu(app: &AppHandle, position: tauri::PhysicalPosition<f64>) {
    if let Some(tray_window) = app.get_webview_window("tray-menu") {
        // Размеры окна меню — берём из конфига Tauri (см. tauri.conf.json):
        const MENU_W: i32 = 200;
        const MENU_H: i32 = 240;

        // Желаемая позиция: смещаем влево-вверх от точки клика, чтобы меню
        // не появлялось ПОД курсором.
        let mut x = position.x as i32 - MENU_W / 2;
        let mut y = position.y as i32 - MENU_H - 10;

        // Клампим в границы монитора, на котором находится точка клика.
        if let Ok(Some(monitor)) = tray_window.monitor_from_point(position.x, position.y) {
            let mp = monitor.position();
            let ms = monitor.size();
            let min_x = mp.x;
            let max_x = mp.x + ms.width as i32 - MENU_W;
            let min_y = mp.y;
            let max_y = mp.y + ms.height as i32 - MENU_H;
            x = x.clamp(min_x, max_x.max(min_x));
            y = y.clamp(min_y, max_y.max(min_y));
        }

        let _ = tray_window.set_position(tauri::Position::Physical(
            tauri::PhysicalPosition { x, y },
        ));
        let _ = tray_window.show();
        let _ = tray_window.set_focus();
    }
}

fn setup_tray_window_blur(app: &AppHandle) {
    let app_handle = app.clone();
    
    if let Some(tray_window) = app.get_webview_window("tray-menu") {
        tray_window.on_window_event(move |event| {
            if let tauri::WindowEvent::Focused(false) = event {
                if let Some(w) = app_handle.get_webview_window("tray-menu") {
                    let _ = w.hide();
                }
            }
        });
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn show_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window.show().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn exit_app(app: AppHandle) {
    app.exit(0);
}
