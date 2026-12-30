use crate::engine::PresenceEngine;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::time::{sleep, Duration};
use url::Url;

const LOGIN_WINDOW_LABEL: &str = "slack-login";
pub(crate) fn detect_safari_user_agent() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args([
                "read",
                "/Applications/Safari.app/Contents/Info.plist",
                "CFBundleShortVersionString",
            ])
            .output()
        {
            if output.status.success() {
                if let Ok(ver) = String::from_utf8(output.stdout) {
                    let clean = ver.trim();
                    if !clean.is_empty() {
                        return format!(
                            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{clean} Safari/605.1.15"
                        );
                    }
                }
            }
        }
    }
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6 Safari/605.1.15".to_string()
}

const SLACK_CAPTURE_JS: &str = r#"
(function () {
  if (window.__slackOnCaptureInstalled) return;
  window.__slackOnCaptureInstalled = true;

  var sent = false;
  var bypassed = false;

  function isSlackHost() {
    var h = (window.location.hostname || '').toLowerCase();
    return h === 'slack.com' || h.endsWith('.slack.com');
  }

  // Keep Slack workspace launch links inside the login window instead of dropping target=_blank
  if (isSlackHost()) {
    var origOpen = window.open;
    window.open = function (url) {
      if (typeof url === 'string' && url.indexOf('slack://') !== 0) {
        window.location.href = url;
        return window;
      }
      return origOpen ? origOpen.apply(this, arguments) : null;
    };
    document.addEventListener('click', function (ev) {
      var el = ev.target && ev.target.closest ? ev.target.closest('a[href]') : null;
      if (!el) return;
      var resolved = el.href || '';
      if (el.getAttribute('target') === '_blank' && resolved.indexOf('http') === 0) {
        ev.preventDefault();
        window.location.href = resolved;
      }
    }, true);
  }

  function tryBypassDesktopRedirect() {
    if (!isSlackHost() || bypassed) return;
    var path = window.location.pathname || '';
    if (path.indexOf('/client/') === 0) return;

    var direct = document.querySelector(
      'a[data-qa="ssb_redirect_open_in_browser"], a[href*="app.slack.com/client"]'
    );
    if (direct && direct.href && direct.href.indexOf('http') === 0) {
      bypassed = true;
      window.location.href = direct.href;
      return;
    }

    var candidates = document.querySelectorAll('a, button');
    for (var i = 0; i < candidates.length; i++) {
      var el = candidates[i];
      var txt = (el.textContent || '').trim().toLowerCase();
      if (
        txt.indexOf('usar slack en el navegador') !== -1 ||
        txt.indexOf('use slack in your browser') !== -1 ||
        txt.indexOf('open slack in your browser') !== -1 ||
        txt.indexOf('abrir slack en el navegador') !== -1 ||
        txt.indexOf('slack en el navegador') !== -1 ||
        txt.indexOf('slack in your browser') !== -1
      ) {
        bypassed = true;
        if (el.href && el.href.indexOf('http') === 0) {
          window.location.href = el.href;
        } else {
          el.click();
        }
        return;
      }
    }
  }

  function extractTeam() {
    if (!isSlackHost()) return null;
    try {
      var raw = window.localStorage.getItem('localConfig_v2');
      if (raw) {
        var parsed = JSON.parse(raw);
        if (parsed && parsed.teams) {
          var teamsMap = parsed.teams;
          var teamIds = Object.keys(teamsMap);
          var chosen = null;
          var match = (window.location.pathname || '').match(/\/client\/(T[A-Z0-9]+)/);
          if (match && teamsMap[match[1]] && teamsMap[match[1]].token) {
            chosen = teamsMap[match[1]];
          }
          if (!chosen && parsed.lastActiveTeamId && teamsMap[parsed.lastActiveTeamId] && teamsMap[parsed.lastActiveTeamId].token) {
            chosen = teamsMap[parsed.lastActiveTeamId];
          }
          if (!chosen) {
            for (var i = 0; i < teamIds.length; i++) {
              var t = teamsMap[teamIds[i]];
              if (t && typeof t.token === 'string' && t.token.indexOf('xoxc-') === 0) {
                chosen = t;
                break;
              }
            }
          }

          if (chosen && typeof chosen.token === 'string' && chosen.token.indexOf('xoxc-') === 0) {
            var workspaceUrl = '';
            if (typeof chosen.url === 'string' && chosen.url.length > 0) {
              workspaceUrl = chosen.url;
            } else if (typeof chosen.domain === 'string' && chosen.domain.length > 0) {
              workspaceUrl = chosen.domain + '.slack.com';
            }

            return {
              token: chosen.token,
              workspaceUrl: workspaceUrl,
              teamName: chosen.name || '',
              teamId: chosen.id || ''
            };
          }
        }
      }

      if (window.boot_data && typeof window.boot_data.api_token === 'string' && window.boot_data.api_token.indexOf('xoxc-') === 0) {
        var bd = window.boot_data;
        var ws = (bd.team_url || window.location.origin || '').replace(/^https?:\/\//, '');
        return {
          token: bd.api_token,
          workspaceUrl: ws,
          teamName: bd.team_name || '',
          teamId: bd.team_id || ''
        };
      }
      return null;
    } catch (_) {
      return null;
    }
  }

  function poll() {
    if (sent) return;
    tryBypassDesktopRedirect();
    var team = extractTeam();
    if (!team) return;

    sent = true;
    var prevTitle = document.title;
    try {
      document.title = '__SLACKON_AUTH__:' + JSON.stringify(team);
    } finally {
      window.setTimeout(function () {
        if (document.title.indexOf('__SLACKON_AUTH__:') === 0) {
          document.title = prevTitle || 'Slack';
        }
      }, 60);
    }
  }

  window.setInterval(poll, 750);
  window.addEventListener('load', poll);
})();
"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedSlackPayload {
    token: String,
    workspace_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackLoginEvent {
    pub status: String, // "opened" | "verifying" | "connected" | "error" | "closed"
    pub message: Option<String>,
}

pub fn open_slack_login_window(
    app: &AppHandle,
    engine: Arc<PresenceEngine>,
    fresh: bool,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(LOGIN_WINDOW_LABEL) {
        if fresh {
            let _ = existing.close();
        } else {
            let _ = existing.unminimize();
            let _ = existing.show();
            let _ = existing.set_focus();
            return Ok(());
        }
    }

    let start_url = Url::parse("https://slack.com/signin#/signin")
        .map_err(|e| format!("URL inválida: {e}"))?;

    let handled = Arc::new(AtomicBool::new(false));
    let handled_title = Arc::clone(&handled);
    let handled_close = Arc::clone(&handled);
    let app_for_title = app.clone();
    let app_for_close = app.clone();
    let engine_for_title = Arc::clone(&engine);

    let user_agent = detect_safari_user_agent();
    let login_win = WebviewWindowBuilder::new(app, LOGIN_WINDOW_LABEL, WebviewUrl::External(start_url))
        .title("Iniciar sesión en Slack · SlackOn")
        .inner_size(980.0, 720.0)
        .min_inner_size(760.0, 560.0)
        .center()
        .incognito(true)
        .user_agent(&user_agent)
        .initialization_script(SLACK_CAPTURE_JS)
        .on_navigation(|url| {
            // Prevent Slack from trying to launch the external desktop app via slack://
            url.scheme() != "slack"
        })
        .on_document_title_changed(move |window, title| {
            let Some(json_str) = title.strip_prefix("__SLACKON_AUTH__:") else {
                return;
            };

            let Ok(payload) = serde_json::from_str::<CapturedSlackPayload>(json_str) else {
                return;
            };

            if handled_title.swap(true, Ordering::SeqCst) {
                return;
            }

            let app_handle = app_for_title.clone();
            let engine = Arc::clone(&engine_for_title);
            let handled_flag = Arc::clone(&handled_title);

            // Spawn off the main thread so WKHTTPCookieStore can safely deliver cookies without blocking.
            tauri::async_runtime::spawn(async move {
                let _ = app_handle.emit(
                    "slack-login-event",
                    SlackLoginEvent {
                        status: "verifying".into(),
                        message: Some("Sesión detectada. Verificando conexión con Slack...".into()),
                    },
                );

                let mut cookie_d: Option<String> = None;
                for _ in 0..8 {
                    sleep(Duration::from_millis(350)).await;
                    if let Ok(cookies) = window.cookies() {
                        if let Some(found) = cookies.into_iter().find(|c| {
                            let is_d = c.name() == "d";
                            let domain_ok = c
                                .domain()
                                .map(|d| d.to_lowercase().contains("slack.com"))
                                .unwrap_or(false);
                            let val_ok = c.value().starts_with("xoxd-");
                            is_d && (domain_ok || val_ok)
                        }) {
                            cookie_d = Some(found.value().to_string());
                            break;
                        }
                    }
                }

                let Some(cookie_val) = cookie_d else {
                    handled_flag.store(false, Ordering::SeqCst);
                    let _ = app_handle.emit(
                        "slack-login-event",
                        SlackLoginEvent {
                            status: "error".into(),
                            message: Some(
                                "No se pudo leer la cookie de sesión de Slack. Intenta abrir tu espacio de trabajo dentro de la ventana.".into(),
                            ),
                        },
                    );
                    return;
                };

                let mut cfg = engine.config();
                cfg.workspace_url = payload.workspace_url;
                cfg.token = payload.token;
                cfg.cookie_d = cookie_val;

                match engine.test_connection(cfg.clone()).await {
                    Ok(identity) => {
                        if let Err(e) = engine.update_config(cfg) {
                            handled_flag.store(false, Ordering::SeqCst);
                            let _ = app_handle.emit(
                                "slack-login-event",
                                SlackLoginEvent {
                                    status: "error".into(),
                                    message: Some(format!("No se pudo guardar la sesión: {e}")),
                                },
                            );
                            return;
                        }

                        // Automatically activate SlackOn so the user is immediately green!
                        engine.start(None);

                        let _ = app_handle.emit(
                            "slack-login-event",
                            SlackLoginEvent {
                                status: "connected".into(),
                                message: Some(format!(
                                    "Conectado como @{} en {}.",
                                    identity.user, identity.team
                                )),
                            },
                        );

                        let _ = window.close();
                        if let Some(main_win) = app_handle.get_webview_window("main") {
                            let _ = main_win.unminimize();
                            let _ = main_win.show();
                            let _ = main_win.set_focus();
                        }
                    }
                    Err(err) => {
                        handled_flag.store(false, Ordering::SeqCst);
                        let _ = app_handle.emit(
                            "slack-login-event",
                            SlackLoginEvent {
                                status: "error".into(),
                                message: Some(err),
                            },
                        );
                    }
                }
            });
        })
        .build()
        .map_err(|e| format!("No se pudo abrir la ventana de inicio de sesión: {e}"))?;

    login_win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            if !handled_close.load(Ordering::SeqCst) {
                let _ = app_for_close.emit(
                    "slack-login-event",
                    SlackLoginEvent {
                        status: "closed".into(),
                        message: None,
                    },
                );
            }
        }
    });

    let _ = app.emit(
        "slack-login-event",
        SlackLoginEvent {
            status: "opened".into(),
            message: Some("Inicia sesión en la ventana de Slack y abre tu espacio de trabajo.".into()),
        },
    );

    Ok(())
}
