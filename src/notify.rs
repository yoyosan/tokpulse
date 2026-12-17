use crate::config::TokPulseConfig;
use crate::live::LiveSnapshot;
use crate::model::ProviderId;
use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant};

const ALERT_COOLDOWN: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub struct AlertManager {
    last_sent: HashMap<(ProviderId, &'static str), Instant>,
}

impl AlertManager {
    pub fn check_and_notify(&mut self, snap: &LiveSnapshot, cfg: &TokPulseConfig) {
        for p in &snap.providers {
            if !p.active {
                continue;
            }
            let Some(diag) = &p.diagnosis else { continue };
            let should_send = match diag.category {
                "model_slow" => cfg.notify_model_slow,
                "compaction_soon" => cfg.notify_compaction,
                "cache_miss_prefill" => cfg.notify_cache_bust,
                _ => false,
            };
            if !should_send {
                continue;
            }
            let key = (p.id, diag.category);
            if let Some(prev) = self.last_sent.get(&key) {
                if prev.elapsed() < ALERT_COOLDOWN {
                    continue;
                }
            }
            self.last_sent.insert(key, Instant::now());
            let title = format!("TokPulse · {}", p.id.display_name());
            let body = format!("{} {}", diag.badge, diag.headline);
            send_os_notification(&title, &body);
        }
    }
}

fn send_os_notification(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc(body),
            esc(title)
        );
        let _ = Command::new("osascript").args(["-e", &script]).spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("notify-send").args([title, body]).spawn();
    }

    #[cfg(target_os = "windows")]
    {
        let esc = |s: &str| s.replace('\'', "''");
        let ps = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $t.GetElementsByTagName('text')[0].AppendChild($t.CreateTextNode('{}')) | Out-Null; \
             $t.GetElementsByTagName('text')[1].AppendChild($t.CreateTextNode('{}')) | Out-Null; \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('TokPulse').Show([Windows.UI.Notifications.ToastNotification]::new($t))",
            esc(title),
            esc(body)
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .spawn();
    }
}
