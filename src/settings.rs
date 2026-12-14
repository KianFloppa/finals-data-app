//! Settings, saved as JSON next to the app's other data:
//! Windows %APPDATA%\FINALS DATA\settings.json, Linux ~/.config/finals-data/settings.json.
//! Every value is checked and clamped on load and on every change from the settings page.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Embark name, e.g. "Name#1234" (a Steam, PlayStation or Xbox name works too).
    pub player: String,
    /// Rank-change pop-ups on top of the game.
    pub overlay: bool,
    pub notify_gain: bool,
    pub notify_drop: bool,
    /// Also pop up when other players move you, without your own score changing.
    pub notify_pushed: bool,
    /// ...but only when that moved you this many places or more.
    pub pushed_min: u32,
    /// Show your rank once when THE FINALS starts.
    pub hello: bool,
    /// Sum up the session when THE FINALS closes.
    pub summary: bool,
    pub sound: bool,
    pub sound_up: String,
    pub sound_down: String,
    pub volume: u32,
    pub corner: String,
    pub scale: u32,
    pub seconds: u32,
    /// Only check the boards while THE FINALS is running.
    pub only_game: bool,
    /// Experimental: read the scoreboard (hold Tab) and show the ranks of the players in the lobby.
    pub scanner: bool,
    pub scan_side: String,
    pub autostart: bool,
    pub close_to_tray: bool,
    pub paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            player: String::new(),
            overlay: true,
            notify_gain: true,
            notify_drop: true,
            notify_pushed: false,
            pushed_min: 50,
            hello: true,
            summary: true,
            sound: true,
            sound_up: "steel".into(),
            sound_down: "soft".into(),
            volume: 60,
            corner: "top-right".into(),
            scale: 100,
            seconds: 7,
            only_game: true,
            scanner: false,
            scan_side: "left".into(),
            autostart: false,
            close_to_tray: true,
            paused: false,
        }
    }
}

pub const SOUNDS_UP: &[&str] = &["steel", "pluck", "bright", "soft", "tap", "none"];
pub const CORNERS: &[&str] = &["top-right", "top-left", "top-center", "bottom-right", "bottom-left"];

fn pick(v: &str, allowed: &[&str], default: &str) -> String {
    if allowed.contains(&v) { v.to_string() } else { default.to_string() }
}

impl Settings {
    pub fn clean(mut self) -> Self {
        let d = Settings::default();
        self.player = self.player.trim().chars().filter(|c| !c.is_control()).take(64).collect();
        self.pushed_min = self.pushed_min.clamp(1, 5000);
        self.sound_up = pick(&self.sound_up, SOUNDS_UP, &d.sound_up);
        self.sound_down = pick(&self.sound_down, SOUNDS_UP, &d.sound_down);
        self.volume = self.volume.min(100);
        self.corner = pick(&self.corner, CORNERS, &d.corner);
        self.scale = self.scale.clamp(60, 200);
        self.seconds = self.seconds.clamp(3, 30);
        self.scan_side = pick(&self.scan_side, &["left", "right"], &d.scan_side);
        self
    }

    pub fn load() -> Self {
        std::fs::read_to_string(config_dir().join("settings.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default()
            .clean()
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join("settings.json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join("settings.json"));
            }
        }
    }
}

fn env_path(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Settings and the small state file.
pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        env_path("APPDATA").unwrap_or_else(std::env::temp_dir).join("FINALS DATA")
    } else {
        env_path("XDG_CONFIG_HOME")
            .or_else(|| env_path("HOME").map(|h| h.join(".config")))
            .unwrap_or_else(std::env::temp_dir)
            .join("finals-data")
    }
}

/// The web view's own data (site storage, cache). Never next to the exe, so a copy in Downloads stays one file.
pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        env_path("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("FINALS DATA")
    } else {
        env_path("XDG_DATA_HOME")
            .or_else(|| env_path("HOME").map(|h| h.join(".local/share")))
            .unwrap_or_else(std::env::temp_dir)
            .join("finals-data")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clean_clamps_everything() {
        let s = Settings { volume: 400, scale: 5, seconds: 999, corner: "middle".into(), sound_up: "x".into(),
            player: "  Name#1234\n ".into(), ..Default::default() }.clean();
        assert_eq!(s.volume, 100);
        assert_eq!(s.scale, 60);
        assert_eq!(s.seconds, 30);
        assert_eq!(s.corner, "top-right");
        assert_eq!(s.sound_up, "steel");
        assert_eq!(s.player, "Name#1234");
    }
    #[test]
    fn unknown_fields_and_missing_fields_are_fine() {
        let s: Settings = serde_json::from_str(r#"{"player":"A#1","future":1}"#).unwrap();
        assert_eq!(s.player, "A#1");
        assert!(s.overlay);
    }
}
