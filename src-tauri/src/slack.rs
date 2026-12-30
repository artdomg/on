use anyhow::{anyhow, Context, Result};
use http::header::{COOKIE, HOST, ORIGIN, USER_AGENT};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use url::Url;

const SLACK_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Slack/4.53.304 Chrome/145.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackIdentity {
    pub user: String,
    pub team: String,
    pub user_id: String,
    pub team_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceInfo {
    pub presence: String,
    pub online: Option<bool>,
    pub auto_away: Option<bool>,
    pub connection_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct AuthTestResp {
    ok: bool,
    error: Option<String>,
    user: Option<String>,
    team: Option<String>,
    user_id: Option<String>,
    team_id: Option<String>,
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BasicResp {
    ok: bool,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GetPresenceResp {
    ok: bool,
    error: Option<String>,
    presence: Option<String>,
    online: Option<bool>,
    auto_away: Option<bool>,
    connection_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct GetWsUrlResp {
    ok: bool,
    error: Option<String>,
    primary_websocket_url: Option<String>,
    routing_context: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RtmConnectResp {
    ok: bool,
    error: Option<String>,
    url: Option<String>,
}

pub struct SlackClient {
    http: reqwest::Client,
    host: String,
    token: String,
    cookie_d: String,
}

impl SlackClient {
    pub fn new(workspace_host: &str, token: &str, cookie_d: &str) -> Result<Self> {
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err(anyhow!("Falta el token de Slack (xoxc- o xoxp-)"));
        }

        let host = if workspace_host.trim().is_empty() {
            "slack.com".to_string()
        } else {
            workspace_host.trim().to_string()
        };

        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))
                .context("El token contiene caracteres inválidos")?,
        );
        headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static(SLACK_USER_AGENT),
        );

        let cookie_d = cookie_d.trim().to_string();
        if !cookie_d.is_empty() {
            headers.insert(
                reqwest::header::COOKIE,
                HeaderValue::from_str(&format!("d={cookie_d}"))
                    .context("La cookie 'd' contiene caracteres inválidos")?,
            );
        }

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .context("No se pudo inicializar el cliente HTTP")?;

        Ok(Self {
            http,
            host,
            token,
            cookie_d,
        })
    }

    fn endpoint(&self, method: &str) -> String {
        format!("https://{}/api/{}", self.host, method)
    }

    pub async fn auth_test(&self) -> Result<SlackIdentity> {
        let resp: AuthTestResp = self
            .http
            .post(self.endpoint("auth.test"))
            .send()
            .await
            .context("Error de red al contactar con Slack")?
            .json()
            .await
            .context("Respuesta inválida de Slack en auth.test")?;

        if !resp.ok {
            return Err(anyhow!(format_slack_error(resp.error.as_deref())));
        }

        Ok(SlackIdentity {
            user: resp.user.unwrap_or_else(|| "usuario".into()),
            team: resp.team.unwrap_or_else(|| self.host.clone()),
            user_id: resp.user_id.unwrap_or_default(),
            team_id: resp.team_id.unwrap_or_default(),
            url: resp
                .url
                .unwrap_or_else(|| format!("https://{}/", self.host)),
        })
    }

    pub async fn set_presence_auto(&self) -> Result<()> {
        let resp: BasicResp = self
            .http
            .post(self.endpoint("users.setPresence"))
            .form(&[("presence", "auto")])
            .send()
            .await
            .context("Error de red en users.setPresence")?
            .json()
            .await
            .context("Respuesta inválida en users.setPresence")?;

        if !resp.ok {
            return Err(anyhow!(format_slack_error(resp.error.as_deref())));
        }
        Ok(())
    }

    pub async fn get_presence(&self, user_id: &str) -> Result<PresenceInfo> {
        let resp: GetPresenceResp = self
            .http
            .get(self.endpoint("users.getPresence"))
            .query(&[("user", user_id)])
            .send()
            .await
            .context("Error de red en users.getPresence")?
            .json()
            .await
            .context("Respuesta inválida en users.getPresence")?;

        if !resp.ok {
            return Err(anyhow!(format_slack_error(resp.error.as_deref())));
        }

        Ok(PresenceInfo {
            presence: resp.presence.unwrap_or_else(|| "unknown".into()),
            online: resp.online,
            auto_away: resp.auto_away,
            connection_count: resp.connection_count,
        })
    }

    /// Resolves the live Slack WebSocket URL using `client.getWebSocketURL` (for xoxc sessions)
    /// with automatic fallback to `rtm.connect` (for legacy xoxp user tokens).
    pub async fn resolve_websocket_url(&self) -> Result<String> {
        if self.token.starts_with("xoxc-") {
            let resp: GetWsUrlResp = self
                .http
                .post(self.endpoint("client.getWebSocketURL"))
                .send()
                .await
                .context("Error de red en client.getWebSocketURL")?
                .json()
                .await
                .context("Respuesta inválida en client.getWebSocketURL")?;

            if resp.ok {
                if let Some(base_url) = resp.primary_websocket_url {
                    let mut url =
                        Url::parse(&base_url).context("URL WebSocket inválida devuelta por Slack")?;
                    {
                        let mut pairs = url.query_pairs_mut();
                        pairs.append_pair("token", &self.token);
                        pairs.append_pair("slack_client", "desktop");
                        pairs.append_pair("sync_desync", "1");
                        pairs.append_pair("batch_presence_aware", "1");
                        pairs.append_pair("no_query_on_subscribe", "1");
                        pairs.append_pair("flannel", "3");
                        if let Some(ctx) = resp.routing_context.as_deref() {
                            if !ctx.is_empty() {
                                pairs.append_pair("gateway_server", ctx);
                            }
                        }
                    }
                    return Ok(url.to_string());
                }
            } else if let Some(err) = resp.error.as_deref() {
                if err != "unknown_method" && err != "not_allowed_token_type" {
                    return Err(anyhow!(format_slack_error(Some(err))));
                }
            }
        }

        // Fallback: rtm.connect for xoxp user tokens
        let rtm: RtmConnectResp = self
            .http
            .post(self.endpoint("rtm.connect"))
            .send()
            .await
            .context("Error de red en rtm.connect")?
            .json()
            .await
            .context("Respuesta inválida en rtm.connect")?;

        if !rtm.ok {
            return Err(anyhow!(format_slack_error(rtm.error.as_deref())));
        }

        rtm.url
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!("Slack no devolvió una URL de WebSocket válida"))
    }

    pub async fn connect_websocket(
        &self,
        ws_url: &str,
    ) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>> {
        let mut request = ws_url
            .into_client_request()
            .context("No se pudo construir la solicitud WebSocket")?;

        let parsed = Url::parse(ws_url).context("URL WebSocket malformada")?;
        if let Some(host_str) = parsed.host_str() {
            request
                .headers_mut()
                .insert(HOST, HeaderValue::from_str(host_str)?);
        }

        request
            .headers_mut()
            .insert(ORIGIN, HeaderValue::from_static("https://app.slack.com"));
        request
            .headers_mut()
            .insert(USER_AGENT, HeaderValue::from_static(SLACK_USER_AGENT));

        if !self.cookie_d.is_empty() {
            request.headers_mut().insert(
                COOKIE,
                HeaderValue::from_str(&format!("d={}", self.cookie_d))?,
            );
        }

        let (stream, _) = connect_async(request)
            .await
            .context("No se pudo abrir la conexión WebSocket con Slack")?;

        Ok(stream)
    }
}

fn format_slack_error(code: Option<&str>) -> String {
    match code.unwrap_or("unknown_error") {
        "invalid_auth" => {
            "Credenciales inválidas (invalid_auth). Verifica tu token y la cookie 'd'.".into()
        }
        "token_revoked" | "token_expired" => {
            "El token expiró o fue revocado. Copia un token nuevo desde Slack.".into()
        }
        "not_authed" => "No autenticado. Revisa que el token y la cookie 'd' estén completos.".into(),
        "account_inactive" => "La cuenta de Slack está inactiva.".into(),
        "missing_scope" => {
            "Al token le faltan permisos (users:write / users:read). Usa una sesión xoxc + cookie d.".into()
        }
        "not_allowed_token_type" => {
            "Este tipo de token no admite conexión en tiempo real. Usa un token de sesión xoxc- junto con la cookie 'd'.".into()
        }
        other => format!("Error de Slack: {other}"),
    }
}
