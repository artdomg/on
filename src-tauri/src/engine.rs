use crate::config::{load_config, save_config, AppConfig, ScheduleConfig};
use crate::power::{is_screen_locked, PowerGuard};
use crate::slack::{SlackClient, SlackIdentity};
use crate::teams::{self, TeamsIdentity};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveTime, Utc};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;
use tokio::time::{interval, sleep, Duration};
use tokio_tungstenite::tungstenite::Message;

const MAX_LOGS: usize = 80;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: u64,
    pub timestamp: String,
    pub level: String, // "info" | "success" | "warn" | "error"
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSnapshot {
    pub active: bool,
    pub mode: String,              // "multi_session" | "slack_session" | "teams_session" | "keep_awake_only"
    pub connection_status: String, // "idle" | "connecting" | "connected" | "reconnecting" | "keep_awake_only" | "error"

    // Slack state
    pub slack_status: String, // "idle" | "connecting" | "connected" | "reconnecting" | "error"
    pub slack_presence: Option<String>,
    pub connection_count: Option<u32>,
    pub identity: Option<SlackIdentity>,
    pub last_ping_at: Option<String>,
    pub last_pong_ms: Option<u64>,
    pub ping_count: u64,
    pub last_error: Option<String>,

    // Microsoft Teams state
    pub teams_status: String, // "idle" | "connecting" | "connected" | "expired" | "error"
    pub teams_presence: Option<String>,
    pub teams_identity: Option<TeamsIdentity>,
    pub teams_pulse_count: u64,
    pub teams_last_pulse_ms: Option<u64>,
    pub teams_last_error: Option<String>,

    // System state
    pub caffeinate_active: bool,
    pub screen_locked: bool,
    pub started_at: Option<String>,
    pub expires_at: Option<String>,
    pub schedule_in_window: bool,
    pub logs: Vec<LogEntry>,
}

impl Default for EngineSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            mode: "keep_awake_only".into(),
            connection_status: "idle".into(),
            slack_status: "idle".into(),
            slack_presence: None,
            connection_count: None,
            identity: None,
            last_ping_at: None,
            last_pong_ms: None,
            ping_count: 0,
            last_error: None,
            teams_status: "idle".into(),
            teams_presence: None,
            teams_identity: None,
            teams_pulse_count: 0,
            teams_last_pulse_ms: None,
            teams_last_error: None,
            caffeinate_active: false,
            screen_locked: false,
            started_at: None,
            expires_at: None,
            schedule_in_window: false,
            logs: Vec::new(),
        }
    }
}

struct InnerState {
    config: AppConfig,
    snapshot: EngineSnapshot,
    power: PowerGuard,
    next_log_id: u64,
    stop_signal: Option<Arc<Notify>>,
    manual_override_off_window_key: Option<String>,
    started_by_schedule: bool,
}

fn compute_mode(cfg: &AppConfig) -> String {
    match (cfg.is_slack_service_enabled(), cfg.is_teams_service_enabled()) {
        (true, true) => "multi_session".into(),
        (true, false) => "slack_session".into(),
        (false, true) => "teams_session".into(),
        (false, false) => "keep_awake_only".into(),
    }
}

fn recompute_overall_status(snap: &mut EngineSnapshot, cfg: &AppConfig) {
    if !snap.active {
        snap.connection_status = "idle".into();
        return;
    }

    let slack_on = cfg.is_slack_service_enabled();
    let teams_on = cfg.is_teams_service_enabled();

    if !slack_on && !teams_on {
        snap.connection_status = "keep_awake_only".into();
        return;
    }

    let slack_connected = slack_on && snap.slack_status == "connected";
    let teams_connected = teams_on && snap.teams_status == "connected";
    if slack_connected || teams_connected {
        snap.connection_status = "connected".into();
        return;
    }

    let any_reconnecting = slack_on && snap.slack_status == "reconnecting";
    if any_reconnecting {
        snap.connection_status = "reconnecting".into();
        return;
    }

    let any_connecting =
        (slack_on && snap.slack_status == "connecting") || (teams_on && snap.teams_status == "connecting");
    if any_connecting {
        snap.connection_status = "connecting".into();
        return;
    }

    snap.connection_status = "error".into();
}

pub struct PresenceEngine {
    app_data_dir: PathBuf,
    app_handle: AppHandle,
    inner: Mutex<InnerState>,
    tray_updater: Mutex<Option<Box<dyn Fn(&EngineSnapshot) + Send + Sync>>>,
}

impl PresenceEngine {
    pub fn new(app_handle: AppHandle, app_data_dir: PathBuf) -> Arc<Self> {
        let config = load_config(&app_data_dir);
        let mut snapshot = EngineSnapshot::default();
        snapshot.mode = compute_mode(&config);
        snapshot.screen_locked = is_screen_locked();
        snapshot.schedule_in_window = is_within_schedule(&config.schedule).is_some();

        if config.teams_connected {
            snapshot.teams_identity = Some(TeamsIdentity {
                name: if config.teams_user_name.is_empty() {
                    "Usuario de Teams".into()
                } else {
                    config.teams_user_name.clone()
                },
                email: config.teams_user_email.clone(),
                url: config.teams_url.clone(),
            });
        }

        let engine = Arc::new(Self {
            app_data_dir,
            app_handle,
            inner: Mutex::new(InnerState {
                config,
                snapshot,
                power: PowerGuard::new(),
                next_log_id: 1,
                stop_signal: None,
                manual_override_off_window_key: None,
                started_by_schedule: false,
            }),
            tray_updater: Mutex::new(None),
        });

        engine.push_log(
            "info",
            "SlackOn listo. Conecta Slack, Microsoft Teams o ambos y activa el control.",
        );
        engine.spawn_scheduler_loop();
        engine
    }

    pub fn set_tray_updater<F>(&self, f: F)
    where
        F: Fn(&EngineSnapshot) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.tray_updater.lock() {
            *guard = Some(Box::new(f));
        }
        let snap = self.snapshot();
        self.notify_ui_and_tray(&snap);
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        self.inner.lock().unwrap().snapshot.clone()
    }

    pub fn config(&self) -> AppConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn update_config(self: &Arc<Self>, new_config: AppConfig) -> Result<AppConfig, String> {
        let sanitized = new_config.sanitized();
        save_config(&self.app_data_dir, &sanitized).map_err(|e| e.to_string())?;

        let was_active: bool;
        let current_expires: Option<DateTime<Utc>>;
        {
            let mut st = self.inner.lock().unwrap();
            was_active = st.snapshot.active;
            current_expires = st
                .snapshot
                .expires_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            st.config = sanitized.clone();
            st.snapshot.mode = compute_mode(&sanitized);
            st.snapshot.schedule_in_window = is_within_schedule(&sanitized.schedule).is_some();

            if was_active {
                let _ = st.power.enable(
                    sanitized.prevent_system_sleep,
                    sanitized.prevent_display_sleep,
                );
                st.snapshot.caffeinate_active = st.power.is_active();
            }
        }

        self.push_log("info", "Configuración guardada.");

        if was_active {
            let remaining_mins = current_expires.and_then(|exp| {
                let diff = (exp - Utc::now()).num_minutes();
                if diff > 0 {
                    Some(diff as u64)
                } else {
                    None
                }
            });
            self.stop_internal(false, false, false);
            self.start_internal(remaining_mins, false);
        }

        Ok(sanitized)
    }

    pub async fn test_connection(&self, config: AppConfig) -> Result<SlackIdentity, String> {
        let cfg = config.sanitized();
        let client = SlackClient::new(&cfg.workspace_url, &cfg.token, &cfg.cookie_d)
            .map_err(|e| e.to_string())?;

        let identity = client.auth_test().await.map_err(|e| e.to_string())?;
        let _ = client.resolve_websocket_url().await.map_err(|e| {
            format!(
                "Autenticado como @{}, pero falló la sesión WebSocket: {e}",
                identity.user
            )
        })?;

        {
            let mut st = self.inner.lock().unwrap();
            st.snapshot.identity = Some(identity.clone());
            st.snapshot.last_error = None;
        }
        self.push_log(
            "success",
            &format!(
                "Slack verificado: @{} en {} (WebSocket disponible).",
                identity.user, identity.team
            ),
        );
        Ok(identity)
    }

    pub fn on_teams_authenticated(
        self: &Arc<Self>,
        identity: TeamsIdentity,
        availability: Option<String>,
    ) {
        let mut cfg = self.config();
        cfg.teams_connected = true;
        cfg.teams_enabled = true;
        cfg.teams_user_name = identity.name.clone();
        cfg.teams_user_email = identity.email.clone();
        if !identity.url.is_empty() {
            cfg.teams_url = identity.url.clone();
        }
        let _ = save_config(&self.app_data_dir, &cfg);

        let was_active: bool;
        let current_expires: Option<DateTime<Utc>>;
        {
            let mut st = self.inner.lock().unwrap();
            was_active = st.snapshot.active;
            current_expires = st
                .snapshot
                .expires_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            st.config = cfg.clone();
            st.snapshot.mode = compute_mode(&cfg);
            st.snapshot.teams_identity = Some(identity.clone());
            st.snapshot.teams_status = "connected".into();
            st.snapshot.teams_presence = availability.or_else(|| Some("Available".into()));
            st.snapshot.teams_last_error = None;
            recompute_overall_status(&mut st.snapshot, &cfg);
        }

        let who = if identity.email.is_empty() {
            identity.name.clone()
        } else {
            identity.email.clone()
        };
        self.push_log(
            "success",
            &format!("Microsoft Teams conectado como {who}. Manteniendo sesión activa en segundo plano."),
        );

        let remaining_mins = current_expires.and_then(|exp| {
            let diff = (exp - Utc::now()).num_minutes();
            if diff > 0 {
                Some(diff as u64)
            } else {
                None
            }
        });

        if was_active {
            // Restart loops so Teams heartbeat joins alongside Slack without closing the Teams webview
            self.stop_internal(false, false, false);
            self.start_internal(remaining_mins, false);
        } else {
            self.start_internal(None, false);
        }
    }

    pub fn on_teams_pulse(
        &self,
        availability: Option<String>,
        rtt_ms: Option<u64>,
        api_confirmed: bool,
        name: Option<String>,
        email: Option<String>,
    ) {
        let mut save_needed: Option<AppConfig> = None;
        let snap = {
            let mut st = self.inner.lock().unwrap();
            let cfg_clone = st.config.clone();
            st.snapshot.teams_status = "connected".into();
            st.snapshot.teams_pulse_count += 1;
            if let Some(av) = availability {
                st.snapshot.teams_presence = Some(av);
            } else if st.snapshot.teams_presence.is_none() {
                st.snapshot.teams_presence = Some("Available".into());
            }
            if let Some(ms) = rtt_ms {
                st.snapshot.teams_last_pulse_ms = Some(ms);
            }
            st.snapshot.teams_last_error = None;

            if let Some(em) = email {
                if !em.is_empty() && st.config.teams_user_email.is_empty() {
                    st.config.teams_user_email = em.clone();
                    if let Some(nm) = name.clone() {
                        if !nm.is_empty() {
                            st.config.teams_user_name = nm;
                        }
                    }
                    st.snapshot.teams_identity = Some(TeamsIdentity {
                        name: st.config.teams_user_name.clone(),
                        email: st.config.teams_user_email.clone(),
                        url: st.config.teams_url.clone(),
                    });
                    save_needed = Some(st.config.clone());
                }
            }

            recompute_overall_status(&mut st.snapshot, &cfg_clone);
            st.snapshot.clone()
        };

        if let Some(cfg) = save_needed {
            let _ = save_config(&self.app_data_dir, &cfg);
        }

        if api_confirmed && snap.teams_pulse_count == 1 {
            self.push_log(
                "success",
                "Latido de actividad de Microsoft Teams confirmado con el servidor.",
            );
        } else {
            self.notify_ui_and_tray(&snap);
        }
    }

    pub fn on_teams_session_expired(&self) {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            let cfg_clone = st.config.clone();
            st.snapshot.teams_status = "expired".into();
            st.snapshot.teams_presence = None;
            st.snapshot.teams_last_error = Some(
                "La sesión de Microsoft Teams expiró. Vuelve a iniciar sesión.".into(),
            );
            recompute_overall_status(&mut st.snapshot, &cfg_clone);
            st.snapshot.clone()
        };
        self.push_log(
            "warn",
            "Sesión de Microsoft Teams expirada. Abre Conexión para iniciar sesión nuevamente.",
        );
        self.notify_ui_and_tray(&snap);
    }

    pub fn start(self: &Arc<Self>, duration_minutes: Option<u64>) -> EngineSnapshot {
        self.start_internal(duration_minutes, false)
    }

    pub fn stop(self: &Arc<Self>) -> EngineSnapshot {
        self.stop_internal(true, false, true)
    }

    pub fn disconnect_slack(self: &Arc<Self>) -> Result<AppConfig, String> {
        let mut cfg = self.config();
        cfg.workspace_url.clear();
        cfg.token.clear();
        cfg.cookie_d.clear();
        save_config(&self.app_data_dir, &cfg).map_err(|e| e.to_string())?;

        let was_active: bool;
        let has_teams: bool;
        {
            let mut st = self.inner.lock().unwrap();
            was_active = st.snapshot.active;
            has_teams = cfg.is_teams_service_enabled();
            st.config = cfg.clone();
            st.snapshot.identity = None;
            st.snapshot.slack_status = "idle".into();
            st.snapshot.slack_presence = None;
            st.snapshot.connection_count = None;
            st.snapshot.last_error = None;
            st.snapshot.ping_count = 0;
            st.snapshot.last_pong_ms = None;
            st.snapshot.mode = compute_mode(&cfg);
        }

        self.push_log("info", "Cuenta de Slack desconectada.");

        if was_active {
            if has_teams {
                self.stop_internal(false, false, false);
                self.start_internal(None, false);
            } else {
                self.stop_internal(true, false, true);
            }
        } else {
            let snap = self.snapshot();
            self.notify_ui_and_tray(&snap);
        }

        Ok(cfg)
    }

    pub fn disconnect_teams(self: &Arc<Self>) -> Result<AppConfig, String> {
        teams::destroy_teams_window(&self.app_handle, true);

        let mut cfg = self.config();
        cfg.teams_connected = false;
        cfg.teams_user_name.clear();
        cfg.teams_user_email.clear();
        cfg.teams_url.clear();
        save_config(&self.app_data_dir, &cfg).map_err(|e| e.to_string())?;

        let was_active: bool;
        let has_slack: bool;
        {
            let mut st = self.inner.lock().unwrap();
            was_active = st.snapshot.active;
            has_slack = cfg.is_slack_service_enabled();
            st.config = cfg.clone();
            st.snapshot.teams_identity = None;
            st.snapshot.teams_status = "idle".into();
            st.snapshot.teams_presence = None;
            st.snapshot.teams_pulse_count = 0;
            st.snapshot.teams_last_pulse_ms = None;
            st.snapshot.teams_last_error = None;
            st.snapshot.mode = compute_mode(&cfg);
        }

        self.push_log("info", "Cuenta de Microsoft Teams desconectada.");

        if was_active {
            if has_slack {
                self.stop_internal(false, false, false);
                self.start_internal(None, false);
            } else {
                self.stop_internal(true, false, true);
            }
        } else {
            let snap = self.snapshot();
            self.notify_ui_and_tray(&snap);
        }

        Ok(cfg)
    }

    pub fn clear_logs(&self) -> EngineSnapshot {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            st.snapshot.logs.clear();
            st.snapshot.clone()
        };
        self.notify_ui_and_tray(&snap);
        snap
    }

    pub fn shutdown(&self) {
        let mut st = self.inner.lock().unwrap();
        if let Some(notify) = st.stop_signal.take() {
            notify.notify_waiters();
        }
        st.power.disable();
        st.snapshot.active = false;
        st.snapshot.caffeinate_active = false;
        drop(st);
        teams::destroy_teams_window(&self.app_handle, false);
    }

    fn start_internal(
        self: &Arc<Self>,
        duration_minutes: Option<u64>,
        by_schedule: bool,
    ) -> EngineSnapshot {
        let (stop_notify, config, expires_at) = {
            let mut st = self.inner.lock().unwrap();
            if let Some(old) = st.stop_signal.take() {
                old.notify_waiters();
            }

            let notify = Arc::new(Notify::new());
            st.stop_signal = Some(notify.clone());
            st.started_by_schedule = by_schedule;
            if !by_schedule {
                st.manual_override_off_window_key = None;
            }

            let prevent_sys = st.config.prevent_system_sleep;
            let prevent_disp = st.config.prevent_display_sleep;
            let power_res = st.power.enable(prevent_sys, prevent_disp);

            let now = Utc::now();
            let exp = duration_minutes.map(|mins| now + ChronoDuration::minutes(mins as i64));

            let cfg_clone = st.config.clone();
            st.snapshot.active = true;
            st.snapshot.started_at = Some(now.to_rfc3339());
            st.snapshot.expires_at = exp.map(|e| e.to_rfc3339());
            st.snapshot.last_error = power_res.err();
            st.snapshot.teams_last_error = None;
            st.snapshot.caffeinate_active = st.power.is_active();
            st.snapshot.ping_count = 0;
            st.snapshot.last_pong_ms = None;
            st.snapshot.teams_pulse_count = 0;
            st.snapshot.teams_last_pulse_ms = None;
            st.snapshot.mode = compute_mode(&cfg_clone);

            st.snapshot.slack_status = if cfg_clone.is_slack_service_enabled() {
                "connecting".into()
            } else {
                "idle".into()
            };
            st.snapshot.teams_status = if cfg_clone.is_teams_service_enabled() {
                "connecting".into()
            } else {
                "idle".into()
            };
            recompute_overall_status(&mut st.snapshot, &cfg_clone);

            (notify, cfg_clone, exp)
        };

        let start_msg = match (
            config.is_slack_service_enabled(),
            config.is_teams_service_enabled(),
        ) {
            (true, true) => {
                "Motor activado: sosteniendo Slack y Microsoft Teams con equipo despierto."
            }
            (true, false) => "Motor activado: conectando sesión de Slack.",
            (false, true) => "Motor activado: sosteniendo sesión de Microsoft Teams.",
            (false, false) => {
                "Modo solo energía activo. Conecta Slack o Microsoft Teams para mantener el estado verde al bloquear."
            }
        };
        self.push_log("info", start_msg);

        // Shared timer + screen-lock supervisor
        {
            let engine = Arc::clone(self);
            let stop = Arc::clone(&stop_notify);
            tauri::async_runtime::spawn(async move {
                let mut tick = interval(Duration::from_secs(6));
                loop {
                    tokio::select! {
                        _ = stop.notified() => break,
                        _ = tick.tick() => {
                            engine.poll_screen_lock();
                            if let Some(exp) = expires_at {
                                if Utc::now() >= exp {
                                    engine.stop_internal(false, true, true);
                                    break;
                                }
                            }
                        }
                    }
                }
            });
        }

        // Slack WebSocket worker
        if config.is_slack_service_enabled() {
            let engine = Arc::clone(self);
            let stop = Arc::clone(&stop_notify);
            let cfg_for_slack = config.clone();
            tauri::async_runtime::spawn(async move {
                engine.run_slack_loop(stop, cfg_for_slack).await;
            });
        }

        // Microsoft Teams persistent hidden WebView + Rust pulse worker
        if config.is_teams_service_enabled() {
            if let Err(err) =
                teams::ensure_teams_window(&self.app_handle, Arc::clone(self), false, false)
            {
                let mut st = self.inner.lock().unwrap();
                let cfg_clone = st.config.clone();
                st.snapshot.teams_status = "error".into();
                st.snapshot.teams_last_error = Some(err.clone());
                recompute_overall_status(&mut st.snapshot, &cfg_clone);
                drop(st);
                self.push_log("error", &format!("Microsoft Teams: {err}"));
            } else {
                let engine = Arc::clone(self);
                let stop = Arc::clone(&stop_notify);
                let pulse_secs = config.ping_interval_secs.max(25);
                tauri::async_runtime::spawn(async move {
                    engine.run_teams_loop(stop, pulse_secs).await;
                });
            }
        }

        self.snapshot()
    }

    fn stop_internal(
        &self,
        user_initiated: bool,
        from_timer: bool,
        close_teams_webview: bool,
    ) -> EngineSnapshot {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            if let Some(notify) = st.stop_signal.take() {
                notify.notify_waiters();
            }
            st.power.disable();
            st.snapshot.active = false;
            st.snapshot.caffeinate_active = false;
            st.snapshot.connection_status = "idle".into();
            st.snapshot.slack_status = "idle".into();
            st.snapshot.teams_status = "idle".into();
            st.snapshot.started_at = None;
            st.snapshot.expires_at = None;
            st.snapshot.last_pong_ms = None;
            st.snapshot.teams_last_pulse_ms = None;
            st.started_by_schedule = false;

            if user_initiated {
                st.manual_override_off_window_key = is_within_schedule(&st.config.schedule);
            }

            st.snapshot.clone()
        };

        if close_teams_webview {
            teams::destroy_teams_window(&self.app_handle, false);
        }

        let msg = if from_timer {
            "Temporizador finalizado. Sesiones detenidas y ahorro de energía restaurado."
        } else if user_initiated {
            "SlackOn pausado. Ahorro de energía restaurado."
        } else if close_teams_webview {
            "Sesiones detenidas por horario programado."
        } else {
            return snap;
        };
        self.push_log("info", msg);
        self.notify_ui_and_tray(&snap);
        snap
    }

    async fn run_teams_loop(self: Arc<Self>, stop: Arc<Notify>, pulse_secs: u64) {
        // Give hidden Teams WebView a brief moment to boot on cold start
        tokio::select! {
            _ = stop.notified() => return,
            _ = sleep(Duration::from_secs(4)) => {}
        }

        let mut ticker = interval(Duration::from_secs(pulse_secs));
        loop {
            tokio::select! {
                _ = stop.notified() => break,
                _ = ticker.tick() => {
                    if let Err(err) = teams::trigger_teams_pulse(&self.app_handle) {
                        // Window might have been closed externally; try reopening hidden
                        if teams::ensure_teams_window(&self.app_handle, Arc::clone(&self), false, false).is_err() {
                            let mut st = self.inner.lock().unwrap();
                            let cfg_clone = st.config.clone();
                            st.snapshot.teams_status = "error".into();
                            st.snapshot.teams_last_error = Some(err.clone());
                            recompute_overall_status(&mut st.snapshot, &cfg_clone);
                            let snap = st.snapshot.clone();
                            drop(st);
                            self.notify_ui_and_tray(&snap);
                        }
                    }
                }
            }
        }
    }

    async fn run_slack_loop(self: Arc<Self>, stop: Arc<Notify>, config: AppConfig) {
        let mut backoff_secs: u64 = 3;

        loop {
            let client =
                match SlackClient::new(&config.workspace_url, &config.token, &config.cookie_d) {
                    Ok(c) => c,
                    Err(e) => {
                        self.set_slack_error(&e.to_string());
                        break;
                    }
                };

            let identity = match client.auth_test().await {
                Ok(id) => {
                    {
                        let mut st = self.inner.lock().unwrap();
                        st.snapshot.identity = Some(id.clone());
                        st.snapshot.last_error = None;
                    }
                    id
                }
                Err(e) => {
                    self.set_slack_error(&e.to_string());
                    self.push_log("error", &format!("Slack: falló autenticación ({e})"));
                    tokio::select! {
                        _ = stop.notified() => break,
                        _ = sleep(Duration::from_secs(backoff_secs)) => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            if let Err(e) = client.set_presence_auto().await {
                self.push_log("warn", &format!("Slack: no se pudo fijar presencia auto ({e})"));
            }

            let ws_url = match client.resolve_websocket_url().await {
                Ok(url) => url,
                Err(e) => {
                    self.set_slack_error(&e.to_string());
                    self.push_log("error", &format!("Slack: no se obtuvo WebSocket ({e})"));
                    tokio::select! {
                        _ = stop.notified() => break,
                        _ = sleep(Duration::from_secs(backoff_secs)) => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            let ws_stream = match client.connect_websocket(&ws_url).await {
                Ok(stream) => stream,
                Err(e) => {
                    self.set_slack_reconnecting(&e.to_string());
                    self.push_log(
                        "warn",
                        &format!("Slack: error al conectar WebSocket ({e}). Reintentando en {backoff_secs}s..."),
                    );
                    tokio::select! {
                        _ = stop.notified() => break,
                        _ = sleep(Duration::from_secs(backoff_secs)) => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            backoff_secs = 3;
            {
                let mut st = self.inner.lock().unwrap();
                let cfg_clone = st.config.clone();
                st.snapshot.slack_status = "connected".into();
                st.snapshot.last_error = None;
                recompute_overall_status(&mut st.snapshot, &cfg_clone);
            }
            self.push_log(
                "success",
                &format!("Slack conectado como @{} ({}).", identity.user, identity.team),
            );

            self.refresh_slack_presence(&client, &identity.user_id).await;

            let (mut ws_sink, mut ws_reader) = ws_stream.split();
            let mut ping_timer = interval(Duration::from_secs(config.ping_interval_secs));
            let mut presence_timer = interval(Duration::from_secs(75));
            let mut ping_seq: u64 = 1;
            let mut pending_ping_sent: Option<Instant> = None;
            let disconnected_reason: Option<String>;

            ping_timer.tick().await;
            presence_timer.tick().await;

            loop {
                tokio::select! {
                    _ = stop.notified() => {
                        let _ = ws_sink.close().await;
                        return;
                    }
                    _ = ping_timer.tick() => {
                        let payload = serde_json::json!({
                            "id": ping_seq,
                            "type": "ping"
                        }).to_string();
                        ping_seq += 1;

                        let sent_at = Instant::now();
                        let send_res = ws_sink.send(Message::Text(payload.into())).await;
                        if let Err(e) = send_res {
                            disconnected_reason = Some(format!("Error enviando heartbeat: {e}"));
                            break;
                        }
                        let _ = ws_sink.send(Message::Ping(Vec::new().into())).await;
                        pending_ping_sent = Some(sent_at);

                        let snap = {
                            let mut st = self.inner.lock().unwrap();
                            st.snapshot.ping_count += 1;
                            st.snapshot.last_ping_at = Some(Utc::now().to_rfc3339());
                            st.snapshot.clone()
                        };
                        self.notify_ui_and_tray(&snap);
                    }
                    _ = presence_timer.tick() => {
                        self.refresh_slack_presence(&client, &identity.user_id).await;
                    }
                    msg = ws_reader.next() => {
                        match msg {
                            Some(Ok(Message::Text(text))) => {
                                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                                    let ev_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                    match ev_type {
                                        "pong" => {
                                            if let Some(started) = pending_ping_sent.take() {
                                                let rtt = started.elapsed().as_millis() as u64;
                                                let snap = {
                                                    let mut st = self.inner.lock().unwrap();
                                                    st.snapshot.last_pong_ms = Some(rtt);
                                                    st.snapshot.clone()
                                                };
                                                self.notify_ui_and_tray(&snap);
                                            }
                                        }
                                        "hello" => {
                                            self.push_log("success", "Slack: handshake completado con el servidor de presencia.");
                                        }
                                        "presence_change" => {
                                            let ev_user = val.get("user").and_then(|v| v.as_str());
                                            let ev_presence = val.get("presence").and_then(|v| v.as_str());
                                            if ev_user == Some(identity.user_id.as_str()) {
                                                if let Some(p) = ev_presence {
                                                    {
                                                        let mut st = self.inner.lock().unwrap();
                                                        st.snapshot.slack_presence = Some(p.to_string());
                                                    }
                                                    if p == "away" {
                                                        self.push_log("warn", "Slack reportó ausente; enviando recuperación de presencia...");
                                                        let _ = client.set_presence_auto().await;
                                                    } else {
                                                        let snap = self.snapshot();
                                                        self.notify_ui_and_tray(&snap);
                                                    }
                                                }
                                            }
                                        }
                                        "goodbye" => {
                                            disconnected_reason = Some("Slack solicitó reconexión ordenada (goodbye).".into());
                                            break;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            Some(Ok(Message::Ping(data))) => {
                                let _ = ws_sink.send(Message::Pong(data)).await;
                            }
                            Some(Ok(Message::Pong(_))) => {
                                if let Some(started) = pending_ping_sent.take() {
                                    let rtt = started.elapsed().as_millis() as u64;
                                    let snap = {
                                        let mut st = self.inner.lock().unwrap();
                                        st.snapshot.last_pong_ms = Some(rtt);
                                        st.snapshot.clone()
                                    };
                                    self.notify_ui_and_tray(&snap);
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                disconnected_reason = Some(format!("WebSocket cerrado por Slack ({:?}).", frame));
                                break;
                            }
                            Some(Err(e)) => {
                                disconnected_reason = Some(format!("Conexión interrumpida: {e}"));
                                break;
                            }
                            None => {
                                disconnected_reason = Some("El flujo WebSocket se cerró inesperadamente.".into());
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }

            if let Some(reason) = disconnected_reason {
                self.set_slack_reconnecting(&reason);
                self.push_log(
                    "warn",
                    &format!("Slack: {reason} Reconectando en {backoff_secs}s..."),
                );
                tokio::select! {
                    _ = stop.notified() => break,
                    _ = sleep(Duration::from_secs(backoff_secs)) => {}
                }
                backoff_secs = (backoff_secs * 2).min(30);
            }
        }
    }

    async fn refresh_slack_presence(&self, client: &SlackClient, user_id: &str) {
        if user_id.is_empty() {
            return;
        }
        if let Ok(info) = client.get_presence(user_id).await {
            let was_away = info.presence == "away";
            let snap = {
                let mut st = self.inner.lock().unwrap();
                st.snapshot.slack_presence = Some(info.presence.clone());
                st.snapshot.connection_count = info.connection_count;
                st.snapshot.clone()
            };
            self.notify_ui_and_tray(&snap);

            if was_away {
                let _ = client.set_presence_auto().await;
            }
        }
    }

    fn poll_screen_lock(&self) {
        let locked = is_screen_locked();
        let changed = {
            let mut st = self.inner.lock().unwrap();
            if st.snapshot.screen_locked != locked {
                st.snapshot.screen_locked = locked;
                true
            } else {
                false
            }
        };

        if changed {
            if locked {
                self.push_log(
                    "info",
                    "Pantalla bloqueada detectada. Manteniendo sesiones y red activas en segundo plano.",
                );
            } else {
                self.push_log("info", "Pantalla desbloqueada.");
            }
        }
    }

    fn spawn_scheduler_loop(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut ticker = interval(Duration::from_secs(20));
            loop {
                ticker.tick().await;
                engine.poll_screen_lock();

                let action = {
                    let mut st = engine.inner.lock().unwrap();
                    let window_key = is_within_schedule(&st.config.schedule);
                    let in_window = window_key.is_some();
                    if st.snapshot.schedule_in_window != in_window {
                        st.snapshot.schedule_in_window = in_window;
                    }

                    if !st.config.schedule.enabled {
                        None
                    } else if let Some(key) = window_key {
                        let overridden =
                            st.manual_override_off_window_key.as_deref() == Some(key.as_str());
                        if !st.snapshot.active && !overridden {
                            Some("start")
                        } else {
                            None
                        }
                    } else {
                        st.manual_override_off_window_key = None;
                        if st.snapshot.active && st.started_by_schedule {
                            Some("stop")
                        } else {
                            None
                        }
                    }
                };

                match action {
                    Some("start") => {
                        engine.push_log("info", "Inicio automático por horario programado.");
                        engine.start_internal(None, true);
                    }
                    Some("stop") => {
                        engine.stop_internal(false, false, true);
                    }
                    _ => {}
                }
            }
        });
    }

    fn set_slack_error(&self, msg: &str) {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            let cfg_clone = st.config.clone();
            st.snapshot.slack_status = "error".into();
            st.snapshot.last_error = Some(msg.to_string());
            recompute_overall_status(&mut st.snapshot, &cfg_clone);
            st.snapshot.clone()
        };
        self.notify_ui_and_tray(&snap);
    }

    fn set_slack_reconnecting(&self, msg: &str) {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            let cfg_clone = st.config.clone();
            st.snapshot.slack_status = "reconnecting".into();
            st.snapshot.last_error = Some(msg.to_string());
            recompute_overall_status(&mut st.snapshot, &cfg_clone);
            st.snapshot.clone()
        };
        self.notify_ui_and_tray(&snap);
    }

    fn push_log(&self, level: &str, message: &str) {
        let snap = {
            let mut st = self.inner.lock().unwrap();
            let id = st.next_log_id;
            st.next_log_id += 1;
            st.snapshot.logs.insert(
                0,
                LogEntry {
                    id,
                    timestamp: Local::now().format("%H:%M:%S").to_string(),
                    level: level.into(),
                    message: message.into(),
                },
            );
            if st.snapshot.logs.len() > MAX_LOGS {
                st.snapshot.logs.truncate(MAX_LOGS);
            }
            st.snapshot.clone()
        };
        self.notify_ui_and_tray(&snap);
    }

    fn notify_ui_and_tray(&self, snap: &EngineSnapshot) {
        let _ = self.app_handle.emit("engine-state", snap);
        if let Ok(guard) = self.tray_updater.lock() {
            if let Some(cb) = guard.as_ref() {
                cb(snap);
            }
        }
    }
}

pub fn is_within_schedule(schedule: &ScheduleConfig) -> Option<String> {
    if !schedule.enabled {
        return None;
    }
    let now = Local::now();
    let weekday = now.weekday().number_from_monday() as u8;
    if !schedule.days.contains(&weekday) {
        return None;
    }
    let start = NaiveTime::parse_from_str(&schedule.start_time, "%H:%M").ok()?;
    let end = NaiveTime::parse_from_str(&schedule.end_time, "%H:%M").ok()?;
    let current = now.time();

    let inside = if start <= end {
        current >= start && current < end
    } else {
        current >= start || current < end
    };

    if inside {
        Some(format!(
            "{}-{}-{}",
            now.format("%Y-%m-%d"),
            schedule.start_time,
            schedule.end_time
        ))
    } else {
        None
    }
}
