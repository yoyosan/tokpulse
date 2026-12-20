use crate::config::TokPulseConfig;
use crate::live::LiveSnapshot;
use crate::model::ProviderId;
use std::collections::HashMap;
use std::process::{Child, Command};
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
            let title = format!("TokPulse · {}", p.id.display_name());
            let body = format!("{} {}", diag.badge, diag.headline);
            if send_os_notification(&title, &body) {
                self.last_sent.insert(key, Instant::now());
            }
        }
    }
}

fn reap_child(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

fn send_os_notification(title: &str, body: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        // Pass title & body as argv to a static AppleScript so no untrusted text is interpolated.
        const SCRIPT: &str = "on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run";
        if let Ok(child) = Command::new("osascript")
            .args(["-e", SCRIPT, "--", title, body])
            .spawn()
        {
            reap_child(child);
            return true;
        }
        false
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(child) = Command::new("notify-send").args([title, body]).spawn() {
            reap_child(child);
            return true;
        }
        false
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Keep the PowerShell script 100% static and pass notification strings via env vars.
        // Use .Item(0)/.Item(1) on WinRT XmlNodeList (indexing via [0]/[1] throws
        // "Collection was modified" in Windows PowerShell 5.1) and Windows PowerShell's
        // registered AUMID so Action Center delivers toasts without requiring an MSIX package.
        const PS: &str = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
             $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $n = $t.GetElementsByTagName('text'); \
             $n.Item(0).AppendChild($t.CreateTextNode($env:TOKPULSE_NOTIFY_TITLE)) | Out-Null; \
             $n.Item(1).AppendChild($t.CreateTextNode($env:TOKPULSE_NOTIFY_BODY)) | Out-Null; \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))";
        if let Ok(child) = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", PS])
            .creation_flags(CREATE_NO_WINDOW)
            .env("TOKPULSE_NOTIFY_TITLE", title)
            .env("TOKPULSE_NOTIFY_BODY", body)
            .spawn()
        {
            reap_child(child);
            return true;
        }
        false
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (title, body);
        false
    }
}
