use crate::auth_window::detect_safari_user_agent;
use crate::engine::PresenceEngine;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use url::Url;

pub const TEAMS_WINDOW_LABEL: &str = "teams-session";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamsIdentity {
    pub name: String,
    pub email: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamsLoginEvent {
    pub status: String, // "opened" | "connected" | "expired" | "error" | "closed"
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamsAuthPayload {
    name: String,
    email: String,
    url: String,
    availability: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamsPulsePayload {
    ok: bool,
    availability: Option<String>,
    rtt_ms: Option<u64>,
    api_confirmed: Option<bool>,
    expired: Option<bool>,
    name: Option<String>,
    email: Option<String>,
}

const TEAMS_INIT_JS: &str = r#"
(function () {
  if (window.__slackOnTeamsInstalled) return;
  window.__slackOnTeamsInstalled = true;

  var authReported = false;
  var webBypassed = false;

  function isTeamsHost() {
    var h = (window.location.hostname || '').toLowerCase();
    return (
      h === 'teams.cloud.microsoft' ||
      h.endsWith('.teams.cloud.microsoft') ||
      h === 'teams.microsoft.com' ||
      h.endsWith('.teams.microsoft.com') ||
      h === 'teams.live.com' ||
      h.endsWith('.teams.live.com')
    );
  }

  function isLoginHost() {
    var h = (window.location.hostname || '').toLowerCase();
    return (
      h.indexOf('login.microsoftonline.com') !== -1 ||
      h.indexOf('login.live.com') !== -1 ||
      h.indexOf('login.windows.net') !== -1
    );
  }

  // 1. Spoof visibility & focus on Teams web hosts so hidden/locked webview stays active
  if (isTeamsHost()) {
    try {
      Object.defineProperty(document, 'hidden', {
        configurable: true,
        get: function () { return false; }
      });
      Object.defineProperty(document, 'webkitHidden', {
        configurable: true,
        get: function () { return false; }
      });
      Object.defineProperty(document, 'visibilityState', {
        configurable: true,
        get: function () { return 'visible'; }
      });
      Document.prototype.hasFocus = function () { return true; };
    } catch (_) {}

    var blockHidden = function (ev) {
      ev.stopImmediatePropagation();
    };
    document.addEventListener('visibilitychange', blockHidden, true);
    document.addEventListener('webkitvisibilitychange', blockHidden, true);
    window.addEventListener('blur', blockHidden, true);

    // 2. Passively observe Teams presence calls to capture real availability & fresh reportmyactivity endpoint
    var origFetch = window.fetch;
    if (typeof origFetch === 'function') {
      window.fetch = function (input, init) {
        var reqUrl = '';
        var reqMethod = 'GET';
        try {
          reqUrl = typeof input === 'string' ? input : (input && input.url ? input.url : '');
          reqMethod = (init && init.method) || (input && input.method) || 'GET';
          if (reqUrl && reqUrl.toLowerCase().indexOf('reportmyactivity') !== -1) {
            var hdrs = {};
            var srcHeaders = (init && init.headers) || (input && input.headers);
            if (srcHeaders && typeof srcHeaders.forEach === 'function') {
              srcHeaders.forEach(function (v, k) { hdrs[k] = v; });
            } else if (srcHeaders && typeof srcHeaders === 'object') {
              Object.keys(srcHeaders).forEach(function (k) { hdrs[k] = srcHeaders[k]; });
            }
            window.__slackOnTeamsActivityReq = {
              url: reqUrl,
              method: reqMethod,
              headers: hdrs,
              body: init && typeof init.body === 'string' ? init.body : '{"isActive":true}'
            };
          }
        } catch (_) {}

        var promise = origFetch.apply(this, arguments);
        if (
          reqUrl &&
          (reqUrl.toLowerCase().indexOf('presence') !== -1 ||
           reqUrl.toLowerCase().indexOf('/api/ups/') !== -1 ||
           reqUrl.toLowerCase().indexOf('reportmyactivity') !== -1)
        ) {
          promise.then(function (resp) {
            if (!resp || !resp.ok) return;
            try {
              resp.clone().json().then(function (data) {
                if (!data) return;
                if (typeof data.availability === 'string') {
                  window.__slackOnTeamsAvailability = data.availability;
                } else if (Array.isArray(data) && data.length > 0 && data[0] && data[0].presence && data[0].presence.availability) {
                  window.__slackOnTeamsAvailability = data[0].presence.availability;
                }
              }).catch(function () {});
            } catch (_) {}
          }).catch(function () {});
        }
        return promise;
      };
    }

    // Keep workspace links inside window
    var origOpen = window.open;
    window.open = function (url) {
      if (typeof url === 'string' && url.indexOf('msteams:') !== 0 && url.indexOf('ms-teams:') !== 0) {
        if (url.indexOf('http') === 0) {
          window.location.href = url;
          return window;
        }
      }
      return origOpen ? origOpen.apply(this, arguments) : null;
    };
  }

  function signalRust(prefix, obj) {
    var prevTitle = document.title;
    try {
      document.title = prefix + JSON.stringify(obj);
    } finally {
      window.setTimeout(function () {
        if (document.title.indexOf(prefix) === 0) {
          document.title = prevTitle || 'Microsoft Teams';
        }
      }, 60);
    }
  }

  function tryBypassDesktopPrompt() {
    if (!isTeamsHost() || webBypassed) return;
    var candidates = document.querySelectorAll('a, button');
    for (var i = 0; i < candidates.length; i++) {
      var el = candidates[i];
      var txt = (el.textContent || '').trim().toLowerCase();
      if (
        txt.indexOf('use the web app instead') !== -1 ||
        txt.indexOf('usar la aplicación web en su lugar') !== -1 ||
        txt.indexOf('usar la aplicacion web en su lugar') !== -1 ||
        txt.indexOf('usar la app web') !== -1 ||
        txt.indexOf('continue on the web') !== -1 ||
        txt.indexOf('continuar en la web') !== -1
      ) {
        webBypassed = true;
        if (el.href && el.href.indexOf('http') === 0) {
          window.location.href = el.href;
        } else {
          el.click();
        }
        return;
      }
    }
  }

  function scanStorageForAccount(storage) {
    if (!storage) return null;
    try {
      for (var i = 0; i < storage.length; i++) {
        var key = storage.key(i);
        if (!key) continue;
        var val = storage.getItem(key);
        if (!val || val.charAt(0) !== '{') continue;
        if (val.indexOf('homeAccountId') === -1 && val.indexOf('username') === -1) continue;
        try {
          var obj = JSON.parse(val);
          if (obj && typeof obj.username === 'string' && obj.username.indexOf('@') !== -1) {
            return {
              name: (obj.name && typeof obj.name === 'string') ? obj.name : obj.username.split('@')[0],
              email: obj.username
            };
          }
          if (obj && obj.account && typeof obj.account.username === 'string') {
            return {
              name: obj.account.name || obj.account.username.split('@')[0],
              email: obj.account.username
            };
          }
        } catch (_) {}
      }
    } catch (_) {}
    return null;
  }

  function hasTeamsShellLoaded() {
    if (!isTeamsHost()) return false;
    return Boolean(
      document.querySelector(
        '[data-tid="app-bar"], [data-tid="teams-app-bar"], [data-tid="me-control-avatar"], [data-tid="chat-list"], [data-tid="left-rail"], [data-tid="title-bar"], #app-bar, [aria-label*="Teams"], [role="navigation"]'
      )
    );
  }

  function extractTeamsAccount() {
    return (
      scanStorageForAccount(window.localStorage) ||
      scanStorageForAccount(window.sessionStorage)
    );
  }

  window.__slackOnExtractTeamsAccount = extractTeamsAccount;
  window.__slackOnIsLoginHost = isLoginHost;
  window.__slackOnSignalRust = signalRust;

  function pollAuth() {
    if (authReported) return;
    tryBypassDesktopPrompt();
    if (!isTeamsHost()) return;

    var account = extractTeamsAccount();
    var shellReady = hasTeamsShellLoaded();
    if (!account && !shellReady) return;
    // Wait until either the Teams shell is mounted OR we have an account AND are past initial auth redirects
    if (!shellReady) return;

    authReported = true;
    signalRust('__SLACKON_TEAMS_AUTH__:', {
      name: (account && account.name) || 'Usuario de Teams',
      email: (account && account.email) || '',
      url: window.location.origin + '/',
      availability: window.__slackOnTeamsAvailability || 'Available'
    });
  }

  window.setInterval(pollAuth, 900);
  window.addEventListener('load', pollAuth);
})();
"#;

const TEAMS_PULSE_JS: &str = r#"
(function () {
  var h = (window.location.hostname || '').toLowerCase();
  var isLogin =
    h.indexOf('login.microsoftonline.com') !== -1 ||
    h.indexOf('login.live.com') !== -1 ||
    h.indexOf('login.windows.net') !== -1;

  function emit(obj) {
    if (typeof window.__slackOnSignalRust === 'function') {
      window.__slackOnSignalRust('__SLACKON_TEAMS_PULSE__:', obj);
    } else {
      var prev = document.title;
      document.title = '__SLACKON_TEAMS_PULSE__:' + JSON.stringify(obj);
      window.setTimeout(function () {
        if (document.title.indexOf('__SLACKON_TEAMS_PULSE__:') === 0) {
          document.title = prev || 'Microsoft Teams';
        }
      }, 60);
    }
  }

  if (isLogin) {
    emit({ ok: false, expired: true });
    return;
  }

  // Dispatch subtle synthetic activity events so Teams Web idle timer stays at 0s
  try {
    var x = 180 + Math.floor(Math.random() * 160);
    var y = 140 + Math.floor(Math.random() * 120);
    var target = document.body || document.documentElement || window;
    target.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientX: x, clientY: y }));
    if (typeof PointerEvent === 'function') {
      target.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: x, clientY: y }));
    }
    window.dispatchEvent(new Event('focus'));
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Shift', code: 'ShiftLeft', bubbles: true }));
  } catch (_) {}

  window.__slackOnPulseSeq = (window.__slackOnPulseSeq || 0) + 1;
  var account = typeof window.__slackOnExtractTeamsAccount === 'function'
    ? window.__slackOnExtractTeamsAccount()
    : null;

  var req = window.__slackOnTeamsActivityReq;
  var shouldConfirmApi = req && req.url && (window.__slackOnPulseSeq % 2 === 1);

  if (shouldConfirmApi) {
    var started = Date.now();
    window.fetch(req.url, {
      method: req.method || 'POST',
      headers: req.headers || { 'Content-Type': 'application/json' },
      body: req.body || '{"isActive":true}',
      credentials: 'include'
    }).then(function (resp) {
      var rtt = Math.max(1, Date.now() - started);
      if (resp.status === 401 || resp.status === 403) {
        // Token rotated; Teams' own MSAL will refresh it on the next synthetic activity cycle
        window.__slackOnTeamsActivityReq = null;
      }
      emit({
        ok: true,
        availability: window.__slackOnTeamsAvailability || 'Available',
        rttMs: resp.ok ? rtt : null,
        apiConfirmed: resp.ok,
        name: account ? account.name : null,
        email: account ? account.email : null
      });
    }).catch(function () {
      emit({
        ok: true,
        availability: window.__slackOnTeamsAvailability || 'Available',
        rttMs: null,
        apiConfirmed: false,
        name: account ? account.name : null,
        email: account ? account.email : null
      });
    });
  } else {
    emit({
      ok: true,
      availability: window.__slackOnTeamsAvailability || 'Available',
      rttMs: null,
      apiConfirmed: false,
      name: account ? account.name : null,
      email: account ? account.email : null
    });
  }
})();
"#;

pub fn ensure_teams_window(
    app: &AppHandle,
    engine: Arc<PresenceEngine>,
    visible: bool,
    fresh: bool,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(TEAMS_WINDOW_LABEL) {
        if fresh {
            let _ = existing.clear_all_browsing_data();
            let _ = existing.destroy();
        } else {
            if visible {
                let _ = existing.unminimize();
                let _ = existing.show();
                let _ = existing.set_focus();
            }
            return Ok(());
        }
    }

    let cfg = engine.config();
    let target_url = if !fresh && cfg.teams_connected && !cfg.teams_url.is_empty() {
        cfg.teams_url.as_str()
    } else {
        "https://teams.microsoft.com/"
    };

    let start_url = Url::parse(target_url)
        .or_else(|_| Url::parse("https://teams.microsoft.com/"))
        .map_err(|e| format!("URL inválida de Teams: {e}"))?;

    let user_agent = detect_safari_user_agent();
    let app_for_title = app.clone();
    let app_for_close = app.clone();
    let engine_for_title = Arc::clone(&engine);
    let engine_for_close = Arc::clone(&engine);
    let initial_auth_handled = Arc::new(AtomicBool::new(!visible && cfg.teams_connected));
    let auth_handled_title = Arc::clone(&initial_auth_handled);

    let win = WebviewWindowBuilder::new(app, TEAMS_WINDOW_LABEL, WebviewUrl::External(start_url))
        .title("Microsoft Teams · SlackOn")
        .inner_size(1020.0, 740.0)
        .min_inner_size(760.0, 560.0)
        .center()
        .visible(visible)
        .user_agent(&user_agent)
        .initialization_script(TEAMS_INIT_JS)
        .on_navigation(|url| {
            let scheme = url.scheme();
            scheme != "msteams" && scheme != "ms-teams"
        })
        .on_document_title_changed(move |window, title| {
            if let Some(json_str) = title.strip_prefix("__SLACKON_TEAMS_AUTH__:") {
                if let Ok(payload) = serde_json::from_str::<TeamsAuthPayload>(json_str) {
                    let is_first_capture = !auth_handled_title.swap(true, Ordering::SeqCst);
                    let app_h = app_for_title.clone();
                    let eng = Arc::clone(&engine_for_title);
                    tauri::async_runtime::spawn(async move {
                        let identity = TeamsIdentity {
                            name: payload.name,
                            email: payload.email,
                            url: payload.url,
                        };
                        eng.on_teams_authenticated(identity.clone(), payload.availability);

                        if is_first_capture {
                            let _ = window.hide();
                            if let Some(main_win) = app_h.get_webview_window("main") {
                                let _ = main_win.unminimize();
                                let _ = main_win.show();
                                let _ = main_win.set_focus();
                            }
                            let _ = app_h.emit(
                                "teams-login-event",
                                TeamsLoginEvent {
                                    status: "connected".into(),
                                    message: Some(if identity.email.is_empty() {
                                        format!("Microsoft Teams conectado ({}).", identity.name)
                                    } else {
                                        format!("Microsoft Teams conectado como {}.", identity.email)
                                    }),
                                },
                            );
                        }
                    });
                }
                return;
            }

            if let Some(json_str) = title.strip_prefix("__SLACKON_TEAMS_PULSE__:") {
                if let Ok(payload) = serde_json::from_str::<TeamsPulsePayload>(json_str) {
                    if payload.expired == Some(true) || !payload.ok {
                        engine_for_title.on_teams_session_expired();
                        let _ = app_for_title.emit(
                            "teams-login-event",
                            TeamsLoginEvent {
                                status: "expired".into(),
                                message: Some(
                                    "Tu sesión de Microsoft Teams expiró. Vuelve a iniciar sesión."
                                        .into(),
                                ),
                            },
                        );
                    } else {
                        engine_for_title.on_teams_pulse(
                            payload.availability,
                            payload.rtt_ms,
                            payload.api_confirmed.unwrap_or(false),
                            payload.name,
                            payload.email,
                        );
                    }
                }
            }
        })
        .build()
        .map_err(|e| format!("No se pudo abrir la ventana de Microsoft Teams: {e}"))?;

    let win_clone = win.clone();
    win.on_window_event(move |ev| match ev {
        WindowEvent::CloseRequested { api, .. } => {
            if engine_for_close.config().teams_connected {
                // Keep Teams webview alive in background when closing the peek window
                api.prevent_close();
                let _ = win_clone.hide();
            }
        }
        WindowEvent::Destroyed => {
            if !engine_for_close.config().teams_connected {
                let _ = app_for_close.emit(
                    "teams-login-event",
                    TeamsLoginEvent {
                        status: "closed".into(),
                        message: None,
                    },
                );
            }
        }
        _ => {}
    });

    if visible {
        let _ = app.emit(
            "teams-login-event",
            TeamsLoginEvent {
                status: "opened".into(),
                message: Some(
                    "Inicia sesión en Microsoft Teams. Al cargar tus chats la ventana se ocultará automáticamente."
                        .into(),
                ),
            },
        );
    }

    Ok(())
}

pub fn trigger_teams_pulse(app: &AppHandle) -> Result<(), String> {
    let Some(win) = app.get_webview_window(TEAMS_WINDOW_LABEL) else {
        return Err("La sesión de Teams no está abierta".into());
    };
    win.eval(TEAMS_PULSE_JS)
        .map_err(|e| format!("No se pudo enviar pulso a Teams: {e}"))
}

pub fn show_teams_window(app: &AppHandle, engine: Arc<PresenceEngine>) -> Result<(), String> {
    ensure_teams_window(app, engine, true, false)
}

pub fn destroy_teams_window(app: &AppHandle, clear_data: bool) {
    if let Some(win) = app.get_webview_window(TEAMS_WINDOW_LABEL) {
        if clear_data {
            let _ = win.clear_all_browsing_data();
        }
        let _ = win.destroy();
    }
}
