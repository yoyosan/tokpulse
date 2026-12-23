use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum AutostartAction {
    Install,
    Uninstall,
    Status,
}

fn current_exe_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("failed to locate current binary: {e}"))
}

pub fn run_autostart(action: AutostartAction) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return macos_autostart(action);

    #[cfg(target_os = "linux")]
    return linux_autostart(action);

    #[cfg(target_os = "windows")]
    return windows_autostart(action);

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = action;
        Err("autostart is only supported on macOS, Linux, and Windows".to_string())
    }
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(any(target_os = "linux", test))]
fn systemd_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

#[cfg(any(target_os = "linux", test))]
fn linux_systemd_unit(exe: &std::path::Path) -> String {
    format!(
        "[Unit]\nDescription=TokPulse AI Throughput Monitor\nPartOf=graphical-session.target\nAfter=graphical-session.target\n\n[Service]\nExecStart={} tray\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=graphical-session.target\n",
        systemd_quote(&exe.display().to_string())
    )
}

#[cfg(target_os = "macos")]
fn macos_autostart(action: AutostartAction) -> Result<(), String> {
    let home = dirs::home_dir().ok_or("could not resolve home directory")?;
    let plist_dir = home.join("Library").join("LaunchAgents");
    let plist_path = plist_dir.join("dev.tokpulse.tray.plist");
    let log_dir = home.join("Library").join("Logs");
    let label = "dev.tokpulse.tray";

    match action {
        AutostartAction::Install => {
            let exe = current_exe_path()?;
            std::fs::create_dir_all(&plist_dir).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;

            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>tray</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>{}</string>
    <key>StandardErrorPath</key>
    <string>{}</string>
</dict>
</plist>
"#,
                xml_escape(&exe.display().to_string()),
                xml_escape(&log_dir.join("tokpulse.log").display().to_string()),
                xml_escape(&log_dir.join("tokpulse.err.log").display().to_string())
            );

            std::fs::write(&plist_path, plist).map_err(|e| e.to_string())?;
            let _ = Command::new("launchctl")
                .args(["unload", "-w"])
                .arg(&plist_path)
                .status();
            let status = Command::new("launchctl")
                .args(["load", "-w"])
                .arg(&plist_path)
                .status()
                .map_err(|e| format!("failed to run launchctl: {e}"))?;
            if !status.success() {
                return Err(format!("launchctl load failed with {status}"));
            }
            println!(
                "Installed & started macOS LaunchAgent: {}",
                plist_path.display()
            );
            Ok(())
        }
        AutostartAction::Uninstall => {
            let _ = Command::new("launchctl")
                .args(["unload", "-w"])
                .arg(&plist_path)
                .status();
            if plist_path.exists() {
                std::fs::remove_file(&plist_path).map_err(|e| e.to_string())?;
            }
            println!("Removed macOS LaunchAgent: {}", plist_path.display());
            Ok(())
        }
        AutostartAction::Status => {
            let installed = plist_path.exists();
            let out = Command::new("launchctl")
                .args(["list"])
                .output()
                .map_err(|e| e.to_string())?;
            let running = String::from_utf8_lossy(&out.stdout).contains(label);
            println!(
                "macOS LaunchAgent ({label}): installed={installed}, loaded={running}\n  plist: {}",
                plist_path.display()
            );
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_autostart(action: AutostartAction) -> Result<(), String> {
    let cfg = dirs::config_dir().ok_or("could not resolve XDG config directory")?;
    let unit_dir = cfg.join("systemd").join("user");
    let unit_path = unit_dir.join("tokpulse.service");

    match action {
        AutostartAction::Install => {
            let exe = current_exe_path()?;
            std::fs::create_dir_all(&unit_dir).map_err(|e| e.to_string())?;
            let unit = linux_systemd_unit(&exe);
            std::fs::write(&unit_path, unit).map_err(|e| e.to_string())?;
            let reload = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status()
                .map_err(|e| format!("failed to run systemctl: {e}"))?;
            if !reload.success() {
                return Err(format!("systemctl daemon-reload failed with {reload}"));
            }
            let enable = Command::new("systemctl")
                .args(["--user", "enable", "--now", "tokpulse.service"])
                .status()
                .map_err(|e| format!("failed to run systemctl: {e}"))?;
            if !enable.success() {
                return Err(format!("systemctl enable failed with {enable}"));
            }
            println!("Installed systemd user unit: {}", unit_path.display());
            Ok(())
        }
        AutostartAction::Uninstall => {
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "--now", "tokpulse.service"])
                .status();
            if unit_path.exists() {
                std::fs::remove_file(&unit_path).map_err(|e| e.to_string())?;
            }
            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
            println!("Removed systemd user unit: {}", unit_path.display());
            Ok(())
        }
        AutostartAction::Status => {
            println!(
                "systemd unit: {} (exists={})",
                unit_path.display(),
                unit_path.exists()
            );
            let _ = Command::new("systemctl")
                .args(["--user", "status", "tokpulse.service", "--no-pager"])
                .status();
            Ok(())
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_run_command(exe: &std::path::Path) -> String {
    format!("conhost.exe --headless \"{}\" tray", exe.display())
}

#[cfg(target_os = "windows")]
fn is_daemon_running() -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], crate::live::LIVE_HTTP_PORT));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(150)).is_ok()
}

#[cfg(target_os = "windows")]
fn windows_autostart(action: AutostartAction) -> Result<(), String> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let name = "TokPulse";
    match action {
        AutostartAction::Install => {
            let exe = current_exe_path()?;
            let val = windows_run_command(&exe);
            let out = Command::new("reg")
                .args(["add", key, "/v", name, "/t", "REG_SZ", "/d", &val, "/f"])
                .output()
                .map_err(|e| format!("failed to run reg.exe: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!("reg add failed ({}): {err}", out.status));
            }
            if is_daemon_running() {
                println!(
                    "Installed Windows Startup entry (headless): {name} -> {val} (daemon already running)"
                );
            } else {
                use std::os::windows::process::CommandExt;
                const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                match Command::new("conhost.exe")
                    .arg("--headless")
                    .arg(&exe)
                    .arg("tray")
                    .creation_flags(CREATE_NEW_PROCESS_GROUP)
                    .spawn()
                {
                    Ok(_) => {
                        println!(
                            "Installed & started Windows Startup entry (headless): {name} -> {val}"
                        );
                    }
                    Err(e) => {
                        println!("Installed Windows Startup entry (headless): {name} -> {val}");
                        eprintln!("warning: could not start tray immediately: {e}");
                    }
                }
            }
            Ok(())
        }
        AutostartAction::Uninstall => {
            let check = Command::new("reg")
                .args(["query", key, "/v", name])
                .output()
                .map_err(|e| format!("failed to run reg.exe: {e}"))?;
            if !check.status.success() {
                println!("Windows Startup entry ({name}) is not installed.");
                return Ok(());
            }
            let out = Command::new("reg")
                .args(["delete", key, "/v", name, "/f"])
                .output()
                .map_err(|e| format!("failed to run reg.exe: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!("reg delete failed ({}): {err}", out.status));
            }
            println!("Removed Windows Startup registry entry: {name}");
            Ok(())
        }
        AutostartAction::Status => {
            let out = Command::new("reg")
                .args(["query", key, "/v", name])
                .output()
                .map_err(|e| format!("failed to run reg.exe: {e}"))?;
            let installed = out.status.success();
            let running = is_daemon_running();
            println!("Windows Startup ({name}): installed={installed}, running={running}");
            if installed {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(line) = stdout.lines().find(|l| l.contains("REG_SZ")) {
                    if let Some((_, cmd)) = line.split_once("REG_SZ") {
                        println!("  command: {}", cmd.trim());
                    }
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_run_command_uses_headless_conhost_and_quotes_exe() {
        let cmd = windows_run_command(std::path::Path::new(
            r"C:\Users\Alice Smith\AppData\Local\tokpulse\bin\tokpulse.exe",
        ));
        assert_eq!(
            cmd,
            r#"conhost.exe --headless "C:\Users\Alice Smith\AppData\Local\tokpulse\bin\tokpulse.exe" tray"#
        );
    }

    #[test]
    fn linux_systemd_unit_binds_to_graphical_session() {
        let unit = linux_systemd_unit(std::path::Path::new("/home/alice/.local/bin/tokpulse"));
        assert!(unit.contains("PartOf=graphical-session.target\n"));
        assert!(unit.contains("After=graphical-session.target\n"));
        assert!(unit.contains("ExecStart=\"/home/alice/.local/bin/tokpulse\" tray\n"));
        assert!(unit.contains("WantedBy=graphical-session.target\n"));
    }
}
