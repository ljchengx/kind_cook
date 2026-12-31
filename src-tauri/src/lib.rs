mod metrics;

use metrics::{Metrics, Sampler};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tauri::menu::{Menu, MenuItem};
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow, WindowEvent};

struct AppState {
    sampler: Sampler,
}

#[derive(Serialize, Deserialize)]
struct SavedPosition {
    x: i32,
    y: i32,
}

#[tauri::command]
fn get_metrics(state: tauri::State<AppState>) -> Metrics {
    state.sampler.sample()
}

#[tauri::command]
fn popup_exit_menu(window: WebviewWindow) -> Result<(), String> {
    let quit = MenuItem::with_id(&window, "quit", "退出", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let menu = Menu::with_items(&window, &[&quit]).map_err(|e| e.to_string())?;
    window.popup_menu(&menu).map_err(|e| e.to_string())
}

fn position_file(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?;
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("window-position.json"))
}

fn restore_position(window: &WebviewWindow) {
    let Some(path) = position_file(window.app_handle()) else {
        return;
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(saved) = serde_json::from_str::<SavedPosition>(&raw) else {
        return;
    };
    let _ = window.set_position(PhysicalPosition::new(saved.x, saved.y));
}

fn save_position(window: &WebviewWindow) {
    let Ok(pos) = window.outer_position() else {
        return;
    };
    let Some(path) = position_file(window.app_handle()) else {
        return;
    };
    let payload = SavedPosition { x: pos.x, y: pos.y };
    if let Ok(raw) = serde_json::to_string(&payload) {
        let _ = fs::write(path, raw);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState {
            sampler: Sampler::new(),
        })
        .invoke_handler(tauri::generate_handler![get_metrics, popup_exit_menu])
        .on_menu_event(|app, event| {
            if event.id() == "quit" {
                app.exit(0);
            }
        })
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                restore_position(&window);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Moved(_) | WindowEvent::CloseRequested { .. }) {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    save_position(&webview);
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
