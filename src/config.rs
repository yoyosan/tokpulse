use crate::model::ProviderId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BarFormat {
    /// Clean smoothed 5m output TPS (e.g. "94 t/s")
    #[default]
    CleanTps,
    /// Output TPS + Prompt read speed (e.g. "94 · 29k/s")
    OutPrompt,
    /// Explicitly labeled Output + Effective wall-clock TPS (e.g. "94 out · 80 eff")
    OutEff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokPulseConfig {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_true")]
    pub colorful_icons: bool,
    #[serde(default = "default_true")]
    pub show_tray_icon: bool,
    #[serde(default = "default_true")]
    pub show_health_badge: bool,
    #[serde(default)]
    pub tray_icon_tps: bool,
    #[serde(default = "default_true")]
    pub multi_model_bar: bool,
    #[serde(default = "default_true")]
    pub show_5h_block: bool,
    #[serde(default = "default_true")]
    pub notify_model_slow: bool,
    #[serde(default)]
    pub notify_cache_bust: bool,
    #[serde(default)]
    pub bar_format: BarFormat,
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    #[serde(default = "default_enabled_providers")]
    pub enabled_providers: Vec<ProviderId>,
}

fn default_true() -> bool {
    true
}

fn default_poll_secs() -> u64 {
    3
}

fn default_enabled_providers() -> Vec<ProviderId> {
    vec![ProviderId::Claude, ProviderId::Gemini, ProviderId::Codex]
}

impl TokPulseConfig {
    pub fn is_provider_enabled(&self, id: ProviderId) -> bool {
        self.enabled_providers.contains(&id)
    }
}

impl Default for TokPulseConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            colorful_icons: true,
            show_tray_icon: true,
            show_health_badge: true,
            tray_icon_tps: false,
            multi_model_bar: true,
            show_5h_block: true,
            notify_model_slow: true,
            notify_cache_bust: false,
            bar_format: BarFormat::CleanTps,
            poll_secs: 3,
            enabled_providers: default_enabled_providers(),
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse")
        .join("config.json")
}

pub fn load_config() -> TokPulseConfig {
    let p = config_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &TokPulseConfig) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize config: {e}"))?;
    let tmp = p.with_extension(format!("json.tmp.{}", std::process::id()));
    std::fs::write(&tmp, &json).map_err(|e| format!("write config temp file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("commit config file: {e}")
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_defaults() {
        let partial: TokPulseConfig = serde_json::from_str(r#"{"colorful_icons": false}"#).unwrap();
        assert!(!partial.colorful_icons);
        assert_eq!(partial.theme, ThemeMode::System);
        assert_eq!(partial.bar_format, BarFormat::CleanTps);
        assert!(partial.show_tray_icon);
        assert!(!partial.tray_icon_tps);
        assert!(partial.show_5h_block);
        assert_eq!(partial.poll_secs, 3);
        assert_eq!(
            partial.enabled_providers,
            vec![ProviderId::Claude, ProviderId::Gemini, ProviderId::Codex]
        );
        assert!(partial.is_provider_enabled(ProviderId::Claude));
        assert!(!partial.is_provider_enabled(ProviderId::Kimi));

        let full = TokPulseConfig {
            theme: ThemeMode::Dark,
            show_tray_icon: false,
            tray_icon_tps: true,
            bar_format: BarFormat::OutPrompt,
            poll_secs: 5,
            ..TokPulseConfig::default()
        };
        let encoded = serde_json::to_string(&full).unwrap();
        let decoded: TokPulseConfig = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.theme, ThemeMode::Dark);
        assert!(!decoded.show_tray_icon);
        assert!(decoded.tray_icon_tps);
        assert_eq!(decoded.bar_format, BarFormat::OutPrompt);
        assert_eq!(decoded.poll_secs, 5);
    }
}
