use std::process::Command;

#[test]
fn cli_version_succeeds() {
    let out = Command::new(env!("CARGO_BIN_EXE_tokpulse"))
        .arg("--version")
        .output()
        .expect("failed to run tokpulse --version");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tokpulse"));
}

#[test]
fn cli_help_lists_all_subcommands() {
    let out = Command::new(env!("CARGO_BIN_EXE_tokpulse"))
        .arg("--help")
        .output()
        .expect("failed to run tokpulse --help");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    for sub in [
        "doctor",
        "summary",
        "report",
        "tray",
        "settings",
        "watch",
        "autostart",
        "plasma",
        "blocks",
        "daily",
    ] {
        assert!(
            stdout.contains(sub),
            "expected subcommand `{sub}` in --help output"
        );
    }
}

#[test]
fn cli_doctor_help_mentions_hygiene_only() {
    let out = Command::new(env!("CARGO_BIN_EXE_tokpulse"))
        .args(["doctor", "--help"])
        .output()
        .expect("failed to run tokpulse doctor --help");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--hygiene-only"));
    assert!(stdout.contains("--window-min"));
}
