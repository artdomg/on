use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleConfig {
    pub enabled: bool,
    /// 1 = Monday .. 7 = Sunday
    pub days: Vec<u8>,
    /// HH:MM in 24h local time
    pub start_time: String,
    /// HH:MM in 24h local time
    pub end_time: String,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            days: vec![1, 2, 3, 4, 5],
            start_time: "09:00".to_string(),
            end_time: "18:00".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub workspace_url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub cookie_d: String,
    #[serde(default = "default_true")]
    pub slack_enabled: bool,

    #[serde(default)]
    pub teams_connected: bool,
    #[serde(default = "default_true")]
    pub teams_enabled: bool,
    #[serde(default)]
    pub teams_user_name: String,
    #[serde(default)]
    pub teams_user_email: String,
    #[serde(default)]
    pub teams_url: String,

    #[serde(default = "default_true")]
    pub prevent_system_sleep: bool,
    #[serde(default)]
    pub prevent_display_sleep: bool,
    #[serde(default = "default_ping_interval")]
    pub ping_interval_secs: u64,
    #[serde(default)]
    pub schedule: ScheduleConfig,
}

fn default_ping_interval() -> u64 {
    25
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            workspace_url: String::new(),
            token: String::new(),
            cookie_d: String::new(),
            slack_enabled: true,
            teams_connected: false,
            teams_enabled: true,
            teams_user_name: String::new(),
            teams_user_email: String::new(),
            teams_url: String::new(),
            prevent_system_sleep: true,
            prevent_display_sleep: false,
            ping_interval_secs: 25,
            schedule: ScheduleConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        self.workspace_url = normalize_workspace_host(&self.workspace_url);
        self.token = self.token.trim().to_string();
        self.cookie_d = normalize_cookie_d(&self.cookie_d);
        self.teams_user_name = self.teams_user_name.trim().to_string();
        self.teams_user_email = self.teams_user_email.trim().to_string();
        self.teams_url = self.teams_url.trim().to_string();
        self.ping_interval_secs = self.ping_interval_secs.clamp(15, 60);
        self.schedule.days.retain(|d| (1..=7).contains(d));
        self.schedule.days.sort_unstable();
        self.schedule.days.dedup();
        self
    }

    pub fn has_slack_credentials(&self) -> bool {
        !self.token.trim().is_empty()
    }

    pub fn is_slack_service_enabled(&self) -> bool {
        self.slack_enabled && self.has_slack_credentials()
    }

    pub fn is_teams_service_enabled(&self) -> bool {
        self.teams_enabled && self.teams_connected
    }
}

pub fn normalize_workspace_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host_part = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .trim()
        .to_lowercase();

    if host_part.is_empty() {
        return String::new();
    }
    if host_part.contains('.') {
        host_part
    } else {
        format!("{host_part}.slack.com")
    }
}

pub fn normalize_cookie_d(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let candidate = trimmed
        .split(';')
        .find_map(|part| {
            let p = part.trim();
            p.strip_prefix("d=").map(str::trim)
        })
        .unwrap_or(trimmed);

    candidate.trim_matches('"').to_string()
}

pub fn config_file_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("config.json")
}

pub fn load_config(app_data_dir: &Path) -> AppConfig {
    let path = config_file_path(app_data_dir);
    if !path.exists() {
        return AppConfig::default();
    }
    match fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str::<AppConfig>(&content)
            .map(AppConfig::sanitized)
            .unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

pub fn save_config(app_data_dir: &Path, config: &AppConfig) -> Result<()> {
    fs::create_dir_all(app_data_dir).context("No se pudo crear el directorio de datos")?;
    let path = config_file_path(app_data_dir);
    let payload = serde_json::to_string_pretty(config)?;
    fs::write(&path, payload).context("No se pudo guardar config.json")?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        let _ = fs::set_permissions(&path, perms);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_workspace_variants() {
        assert_eq!(normalize_workspace_host("mi-empresa"), "mi-empresa.slack.com");
        assert_eq!(
            normalize_workspace_host("https://Mi-Empresa.slack.com/client/T123/C456"),
            "mi-empresa.slack.com"
        );
        assert_eq!(normalize_workspace_host(""), "");
    }

    #[test]
    fn normalizes_cookie_variants() {
        assert_eq!(normalize_cookie_d("d=xoxd-abc123; path=/"), "xoxd-abc123");
        assert_eq!(normalize_cookie_d("xoxd-abc123"), "xoxd-abc123");
    }

    #[test]
    fn backwards_compatible_config_deserialization() {
        let old_json = r#"{
            "workspaceUrl": "arketa.slack.com",
            "token": "xoxc-123",
            "cookieD": "xoxd-456",
            "preventSystemSleep": true,
            "preventDisplaySleep": false,
            "pingIntervalSecs": 25,
            "schedule": { "enabled": false, "days": [1,2,3,4,5], "startTime": "09:00", "endTime": "18:00" }
        }"#;
        let parsed: AppConfig = serde_json::from_str(old_json).unwrap();
        assert!(parsed.slack_enabled);
        assert!(!parsed.teams_connected);
        assert!(parsed.teams_enabled);
        assert!(parsed.is_slack_service_enabled());
        assert!(!parsed.is_teams_service_enabled());
    }
}
