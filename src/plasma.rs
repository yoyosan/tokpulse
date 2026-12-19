use std::path::PathBuf;

const METADATA_JSON: &str = include_str!("../assets/plasma/metadata.json");
const MAIN_QML: &str = include_str!("../assets/plasma/contents/ui/main.qml");
const CONFIG_GENERAL_QML: &str = include_str!("../assets/plasma/contents/ui/configGeneral.qml");
const CONFIG_QML: &str = include_str!("../assets/plasma/contents/config/config.qml");
const MAIN_XML: &str = include_str!("../assets/plasma/contents/config/main.xml");

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum PlasmaAction {
    Install,
    Uninstall,
    Status,
}

fn plasmoid_dir() -> Result<PathBuf, String> {
    let base = dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .ok_or("could not resolve local share directory")?;
    Ok(base
        .join("plasma")
        .join("plasmoids")
        .join("dev.tokpulse.widget"))
}

pub fn run_plasma(action: PlasmaAction) -> Result<(), String> {
    let dir = plasmoid_dir()?;
    match action {
        PlasmaAction::Install => {
            let ui_dir = dir.join("contents").join("ui");
            let cfg_dir = dir.join("contents").join("config");
            std::fs::create_dir_all(&ui_dir)
                .map_err(|e| format!("create plasmoid ui directory: {e}"))?;
            std::fs::create_dir_all(&cfg_dir)
                .map_err(|e| format!("create plasmoid config directory: {e}"))?;
            std::fs::write(dir.join("metadata.json"), METADATA_JSON)
                .map_err(|e| format!("write metadata.json: {e}"))?;
            std::fs::write(ui_dir.join("main.qml"), MAIN_QML)
                .map_err(|e| format!("write main.qml: {e}"))?;
            std::fs::write(ui_dir.join("configGeneral.qml"), CONFIG_GENERAL_QML)
                .map_err(|e| format!("write configGeneral.qml: {e}"))?;
            std::fs::write(cfg_dir.join("config.qml"), CONFIG_QML)
                .map_err(|e| format!("write config.qml: {e}"))?;
            std::fs::write(cfg_dir.join("main.xml"), MAIN_XML)
                .map_err(|e| format!("write main.xml: {e}"))?;
            println!("Installed KDE Plasma 6 panel widget to: {}", dir.display());
            println!("\nNext steps in KDE Plasma:");
            println!("  1. Right-click your KDE panel -> Add Widgets...");
            println!("  2. Search for \"TokPulse\" and drag it onto your panel.");
            println!(
                "  3. Make sure `tokpulse tray` (or `tokpulse autostart install`) is running."
            );
            Ok(())
        }
        PlasmaAction::Uninstall => {
            if dir.exists() {
                std::fs::remove_dir_all(&dir)
                    .map_err(|e| format!("remove plasmoid directory: {e}"))?;
                println!("Removed KDE Plasma 6 widget: {}", dir.display());
            } else {
                println!("KDE Plasma 6 widget is not installed.");
            }
            Ok(())
        }
        PlasmaAction::Status => {
            let installed = dir.join("metadata.json").is_file()
                && dir.join("contents").join("ui").join("main.qml").is_file()
                && dir
                    .join("contents")
                    .join("ui")
                    .join("configGeneral.qml")
                    .is_file()
                && dir
                    .join("contents")
                    .join("config")
                    .join("config.qml")
                    .is_file()
                && dir
                    .join("contents")
                    .join("config")
                    .join("main.xml")
                    .is_file();
            let live_json = crate::db::state_dir().join("live.json");
            let has_live = live_json.is_file();
            println!(
                "KDE Plasma 6 widget (dev.tokpulse.widget): installed={installed}, live.json={has_live}\n  path: {}",
                dir.display()
            );
            Ok(())
        }
    }
}
