//! The choices kept between runs, in `%APPDATA%\farfromthetree\settings.json`.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: f64,
    /// The audio output's Windows endpoint id; None is the default output.
    pub output: Option<String>,
    /// `#rrggbb`
    pub accent: String,
    /// Show the song on Discord.
    pub discord: bool,
    /// Show the playing song's cover under the sidebar.
    pub cover: bool,
    /// How large everything is drawn, in percent; None follows Windows' text size.
    pub size: Option<u16>,
    /// Stronger greys and lines; None follows Windows' contrast themes.
    pub contrast: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { volume: 0.5, output: None, accent: "#ff7a45".into(), discord: false, cover: true, size: None, contrast: None }
    }
}

pub fn path() -> PathBuf {
    farfromthetree_apple::config_dir().join("settings.json")
}

/// The saved settings, or the defaults where there are none or they cannot be read.
pub fn load(path: &Path) -> Settings {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    /// One at a time: they share the temporary file.
    static SAVING: Mutex<()> = Mutex::new(());
    let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    // On the disk before it takes the old one's place, or a power cut can leave it empty.
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(settings)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// `#rrggbb` as red, green and blue.
pub fn rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let digits = hex.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_damage_reads_as_defaults() {
        let dir = std::env::temp_dir().join(format!("farfromthetree-settings-{}", std::process::id()));
        let file = dir.join("settings.json");
        assert_eq!(load(&file), Settings::default());
        let s = Settings {
            volume: 0.25,
            output: Some("x".into()),
            accent: "#00ff00".into(),
            discord: true,
            cover: false,
            size: Some(150),
            contrast: Some(true),
        };
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
        std::fs::write(&file, "{\"volume\": 0.75}").unwrap();
        assert_eq!(load(&file), Settings { volume: 0.75, ..Settings::default() });
        std::fs::write(&file, "nonsense").unwrap();
        assert_eq!(load(&file), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn colours_parse_or_do_not() {
        assert_eq!(rgb("#ff7a45"), Some((255, 122, 69)));
        for bad in ["", "ff7a45", "#ff7a4", "#gg0000", "#ééé"] {
            assert_eq!(rgb(bad), None, "{bad}");
        }
    }
}
