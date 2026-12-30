mod auth_window;
mod config;
mod engine;
mod power;
mod slack;
mod teams;

use config::AppConfig;
use engine::{EngineSnapshot, PresenceEngine};
use slack::SlackIdentity;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State, WindowEvent};

#[tauri::command]
fn get_state(engine: State<'_, Arc<PresenceEngine>>) -> EngineSnapshot {
    engine.snapshot()
}

#[tauri::command]
fn get_config(engine: State<'_, Arc<PresenceEngine>>) -> AppConfig {
    engine.config()
}

#[tauri::command]
fn save_config(
    engine: State<'_, Arc<PresenceEngine>>,
    config: AppConfig,
) -> Result<AppConfig, String> {
    engine.update_config(config)
}

#[tauri::command]
async fn test_slack_connection(
    engine: State<'_, Arc<PresenceEngine>>,
    config: AppConfig,
) -> Result<SlackIdentity, String> {
    engine.test_connection(config).await
}

#[tauri::command]
fn start_engine(
    engine: State<'_, Arc<PresenceEngine>>,
    duration_minutes: Option<u64>,
) -> EngineSnapshot {
    engine.start(duration_minutes)
}

#[tauri::command]
fn stop_engine(engine: State<'_, Arc<PresenceEngine>>) -> EngineSnapshot {
    engine.stop()
}

#[tauri::command]
fn clear_logs(engine: State<'_, Arc<PresenceEngine>>) -> EngineSnapshot {
    engine.clear_logs()
}

#[tauri::command]
fn open_slack_login(
    app: tauri::AppHandle,
    engine: State<'_, Arc<PresenceEngine>>,
    fresh: Option<bool>,
) -> Result<(), String> {
    auth_window::open_slack_login_window(&app, Arc::clone(&engine), fresh.unwrap_or(false))
}

#[tauri::command]
fn disconnect_slack(engine: State<'_, Arc<PresenceEngine>>) -> Result<AppConfig, String> {
    engine.disconnect_slack()
}

#[tauri::command]
fn open_teams_login(
    app: tauri::AppHandle,
    engine: State<'_, Arc<PresenceEngine>>,
    fresh: Option<bool>,
) -> Result<(), String> {
    teams::ensure_teams_window(&app, Arc::clone(&engine), true, fresh.unwrap_or(false))
}

#[tauri::command]
fn show_teams_window(
    app: tauri::AppHandle,
    engine: State<'_, Arc<PresenceEngine>>,
) -> Result<(), String> {
    teams::show_teams_window(&app, Arc::clone(&engine))
}

#[tauri::command]
fn disconnect_teams(engine: State<'_, Arc<PresenceEngine>>) -> Result<AppConfig, String> {
    engine.disconnect_teams()
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("slack-on"));

            let engine = PresenceEngine::new(app.handle().clone(), app_data_dir);
            app.manage(Arc::clone(&engine));

            let status_item =
                MenuItem::with_id(app, "status", "Estado: En pausa", false, None::<&str>)?;
            let toggle_item =
                MenuItem::with_id(app, "toggle", "Activar SlackOn", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let open_item =
                MenuItem::with_id(app, "open", "Abrir ventana", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&status_item, &toggle_item, &sep1, &open_item, &quit_item],
            )?;

            let tray_engine = Arc::clone(&engine);
            let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                .menu(&menu)
                .tooltip("SlackOn · En pausa")
                .show_menu_on_left_click(false)
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "toggle" => {
                        if tray_engine.snapshot().active {
                            tray_engine.stop();
                        } else {
                            tray_engine.start(None);
                        }
                    }
                    "open" => show_main_window(app_handle),
                    "quit" => {
                        tray_engine.shutdown();
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }

            let tray = tray_builder.build(app)?;

            let status_item_clone = status_item.clone();
            let toggle_item_clone = toggle_item.clone();
            let tray_clone = tray.clone();

            engine.set_tray_updater(move |snap| {
                let (status_text, tooltip) = if !snap.active {
                    ("Estado: En pausa".to_string(), "SlackOn · En pausa".to_string())
                } else {
                    let slack_ok = snap.slack_status == "connected";
                    let teams_ok = snap.teams_status == "connected";
                    match (slack_ok, teams_ok) {
                        (true, true) => (
                            "Estado: Slack y Teams activos".to_string(),
                            "SlackOn · Slack y Teams activos".to_string(),
                        ),
                        (true, false) => (
                            "Estado: Slack activo".to_string(),
                            "SlackOn · Slack activo".to_string(),
                        ),
                        (false, true) => (
                            "Estado: Teams activo".to_string(),
                            "SlackOn · Teams activo".to_string(),
                        ),
                        (false, false) => match snap.connection_status.as_str() {
                            "connecting" | "reconnecting" => (
                                "Estado: Conectando...".to_string(),
                                "SlackOn · Conectando".to_string(),
                            ),
                            "keep_awake_only" => (
                                "Estado: Solo energía".to_string(),
                                "SlackOn · Solo energía".to_string(),
                            ),
                            "error" => (
                                "Estado: Error de conexión".to_string(),
                                "SlackOn · Error de conexión".to_string(),
                            ),
                            _ => ("Estado: Activo".to_string(), "SlackOn · Activo".to_string()),
                        },
                    }
                };

                let _ = status_item_clone.set_text(status_text);
                let _ = toggle_item_clone.set_text(if snap.active {
                    "Pausar SlackOn"
                } else {
                    "Activar SlackOn"
                });
                let _ = tray_clone.set_tooltip(Some(tooltip));
            });

            if let Some(main_win) = app.get_webview_window("main") {
                let win_clone = main_win.clone();
                main_win.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win_clone.hide();
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            get_config,
            save_config,
            test_slack_connection,
            start_engine,
            stop_engine,
            clear_logs,
            open_slack_login,
            disconnect_slack,
            open_teams_login,
            show_teams_window,
            disconnect_teams
        ])
        .build(tauri::generate_context!())
        .expect("error al construir SlackOn")
        .run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                if let Some(engine) = app_handle.try_state::<Arc<PresenceEngine>>() {
                    engine.shutdown();
                }
            }
        });
}
