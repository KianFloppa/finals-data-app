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
    /// Lobby ranks panel: where ("bottom-left" below the scoreboard, "top-left", "left", "bottom-right", "top-right",
    /// "right", "bottom-center"), how it looks ("compact", "full", "minimal") and its own size in percent.
    pub scan_pos: String,
    pub scan_look: String,
    pub scan_scale: u32,
    /// Lobby ranks: which mode's rank to show. "auto" (the mode played last), "ranked", or a board name like
    /// "Team Deathmatch".
    pub lobby_board: String,
    /// Lobby ranks: players not on that mode's top 10,000 show their best other mode.
    pub lobby_best: bool,
    /// Lobby ranks: read the scoreboard again every second while the key is held, instead of once per press.
    pub scan_live: bool,
    pub autostart: bool,
    pub close_to_tray: bool,
    pub paused: bool,
    /// Boards without pop-ups, by their name ("Team Deathmatch", "Ranked"...), so it lasts across seasons.
    pub muted: Vec<String>,
    /// Look for updates and install them without being asked. Off until the player answered the question at the first
    /// start. Settings from before 1.8.1 don't have these two: there it has always been on, and nobody is asked again.
    #[serde(default = "yes")]
    pub auto_update: bool,
    #[serde(default = "yes")]
    pub update_asked: bool,
    /// Pop-up when an app update is ready, and one after it installed.
    pub notify_update: bool,
    /// Pop-up as soon as THE FINALS is detected.
    pub detect_toast: bool,
    /// 1.12.0: every so many minutes in the game a tiny see-through "is running" for 3 seconds, without a sound
    pub remind: bool,
    pub remind_min: u32,
    /// Stream overlay for OBS, served by the app on this computer only (127.0.0.1).
    pub stream: bool,
    /// Ctrl+Shift+F9 shows your rank as a pop-up, also in game (a normal system hotkey, no keyboard hook).
    pub hotkey: bool,
    /// 1.8.0: which keys, like "Ctrl+Shift+F9"
    pub hotkey_keys: String,
    /// 1.10.0: this key puts the whole app over the game, and takes it away again
    pub over: bool,
    pub over_keys: String,
    /// ... and this one the aim training
    pub aim: bool,
    pub aim_keys: String,
    /// Help the server status page (1.2.0): send region pings (no name, no ID, no IP stored) every 10 minutes while
    /// THE FINALS runs and after each ping test. Off until the player turns it on.
    pub share_ping: bool,
    /// 1.3.0: pop-up when a picked server region shows "failing" on the status page (off by default) ...
    pub server_warn: bool,
    /// ... these regions (the status page's ids, e.g. "europe-west1").
    pub server_regions: Vec<String>,
    /// 1.3.0: pop-ups 7 days and 1 day before the season ends.
    pub season_remind: bool,
    /// 1.3.0: "Pause pop-ups for 1 hour" from the tray: when the pause ends (seconds since 1970), 0 = no timer.
    pub pause_until: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            player: String::new(),
            overlay: true,
            notify_gain: true,
            notify_drop: true,
            notify_pushed: false,
            pushed_min: 1,
            hello: true,
            summary: true,
            sound: true,
            sound_up: "rhea".into(),
            sound_down: "titan".into(),
            volume: 60,
            corner: "top-right".into(),
            scale: 100,
            seconds: 7,
            only_game: true,
            scanner: false,
            scan_side: "left".into(),
            scan_pos: "bottom-left".into(),
            scan_look: "compact".into(),
            scan_scale: 100,
            lobby_board: "auto".into(),
            lobby_best: true,
            scan_live: false,
            autostart: false,
            close_to_tray: true,
            paused: false,
            muted: vec![],
            auto_update: false,
            update_asked: false,
            notify_update: true,
            detect_toast: true,
            remind: true,
            remind_min: 15,
            stream: true,
            hotkey: true,
            hotkey_keys: "Ctrl+Shift+F9".into(),
            over: true,
            over_keys: "Ctrl+Shift+F10".into(),
            aim: true,
            aim_keys: "Ctrl+Shift+F11".into(),
            share_ping: false,
            server_warn: false,
            server_regions: vec![],
            season_remind: true,
            pause_until: 0,
        }
    }
}

/// Built-in sounds (Android Open Source Project, see assets/sounds/CREDITS.md), "custom" = the player's own file.
/// Where the lobby ranks panel can be (the default keeps every scoreboard column free).
pub const PANEL_POS: &[&str] = &["bottom-left", "top-left", "left", "bottom-right", "top-right", "right", "bottom-center"];

pub const SOUNDS: &[&str] = &["rhea", "carme", "tethys", "europa", "ariel", "ceres", "titan", "iapetus", "salacia", "custom", "none"];
pub const CORNERS: &[&str] = &["top-right", "top-left", "top-center", "bottom-right", "bottom-left"];

/// The rank hotkey. A plain letter or number is refused: it would never reach the game or a chat again.
pub fn hotkey(keys: &str) -> Option<global_hotkey::hotkey::HotKey> {
    let k: global_hotkey::hotkey::HotKey = keys.parse().ok()?;
    let last = keys.rsplit('+').next().unwrap_or("").trim().to_ascii_uppercase();
    let alone = last.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()) || ["INSERT", "PAUSE", "SCROLLLOCK"].contains(&last.as_str());
    let held = keys.split('+').map(|p| p.trim().to_ascii_uppercase()).any(|p| ["CTRL", "ALT"].contains(&p.as_str()));
    (alone || held).then_some(k)
}

fn yes() -> bool {
    true
}

fn pick(v: &str, allowed: &[&str], default: &str) -> String {
    if allowed.contains(&v) { v.to_string() } else { default.to_string() }
}

impl Settings {
    pub fn clean(mut self) -> Self {
        let d = Settings::default();
        self.player = self.player.trim().chars().filter(|c| !c.is_control()).take(64).collect();
        self.pushed_min = self.pushed_min.clamp(1, 5000);
        let lb = self.lobby_board.trim();
        self.lobby_board = if !lb.is_empty() && lb.len() <= 32 && lb.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') {
            lb.to_string()
        } else {
            d.lobby_board.clone()
        };
        self.sound_up = pick(&self.sound_up, SOUNDS, &d.sound_up);
        self.sound_down = pick(&self.sound_down, SOUNDS, &d.sound_down);
        if hotkey(&self.hotkey_keys).is_none() {
            self.hotkey_keys = d.hotkey_keys.clone();
        }
        if hotkey(&self.over_keys).is_none() {
            self.over_keys = d.over_keys.clone();
        }
        if hotkey(&self.aim_keys).is_none() {
            self.aim_keys = d.aim_keys.clone();
        }
        self.volume = self.volume.min(100);
        self.remind_min = self.remind_min.clamp(5, 120);
        self.corner = pick(&self.corner, CORNERS, &d.corner);
        self.scale = self.scale.clamp(60, 200);
        self.seconds = self.seconds.clamp(3, 30);
        self.scan_side = pick(&self.scan_side, &["left", "right"], &d.scan_side);
        self.scan_pos = pick(&self.scan_pos, PANEL_POS, &d.scan_pos);
        self.scan_look = pick(&self.scan_look, &["compact", "full", "minimal"], &d.scan_look);
        self.scan_scale = self.scan_scale.clamp(60, 160);
        self.server_regions = self
            .server_regions
            .iter()
            .filter(|r| !r.is_empty() && r.len() <= 32 && r.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
            .take(30)
            .cloned()
            .collect();
        if !self.paused {
            self.pause_until = 0;
        }
        self.muted = self
            .muted
            .iter()
            .map(|m| m.trim().chars().filter(|c| !c.is_control()).take(40).collect::<String>())
            .filter(|m| !m.is_empty())
            .take(40)
            .collect();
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
        if let Ok(s) = serde_json::to_string_pretty(self)
            && std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join("settings.json"));
            }
    }
}

/// The player's own sound for "up" or "down", kept as a data URL (audio only, at most 2 MB).
pub fn custom_sound(which: &str) -> Option<String> {
    if which != "up" && which != "down" {
        return None;
    }
    std::fs::read_to_string(config_dir().join(format!("sound-{which}.txt"))).ok().filter(|d| valid_sound(d))
}

pub fn valid_sound(data: &str) -> bool {
    const OK: &[&str] = &["audio/mpeg", "audio/mp3", "audio/ogg", "audio/wav", "audio/x-wav", "audio/wave", "audio/webm", "audio/aac", "audio/flac", "audio/x-flac", "audio/mp4", "audio/x-m4a"];
    let Some(rest) = data.strip_prefix("data:") else { return false };
    let Some((mime, b64)) = rest.split_once(";base64,") else { return false };
    OK.contains(&mime) && b64.len() <= 2_800_000 && b64.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/' || c == b'=')
}

pub fn save_custom_sound(which: &str, data: &str) -> Result<(), String> {
    if which != "up" && which != "down" {
        return Err("unknown slot".into());
    }
    if !valid_sound(data) {
        return Err("Use an mp3, ogg or wav file of at most 2 MB".into());
    }
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("sound-{which}.txt")), data).map_err(|e| e.to_string())
}

/// Puts the given settings back to their defaults; the player name always stays.
pub fn reset(cur: &Settings, keys: Option<&[String]>) -> Settings {
    let d = Settings::default();
    let mut a = serde_json::to_value(cur).unwrap_or_default();
    let b = serde_json::to_value(&d).unwrap_or_default();
    if let (Some(a), Some(b)) = (a.as_object_mut(), b.as_object()) {
        for (k, v) in b {
            if ["player", "auto_update", "update_asked"].contains(&k.as_str()) {
                continue;
            }
            if keys.is_none_or(|ks| ks.iter().any(|x| x == k)) {
                a.insert(k.clone(), v.clone());
            }
        }
    }
    serde_json::from_value::<Settings>(a).unwrap_or(d).clean()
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
        assert_eq!(s.sound_up, "rhea");
        assert_eq!(s.player, "Name#1234");
    }
    #[test]
    fn reset_keeps_the_player_and_only_the_asked_keys() {
        let cur = Settings { player: "A#1".into(), volume: 10, scale: 150, ..Default::default() };
        let r = reset(&cur, Some(&["volume".to_string()]));
        assert_eq!((r.player.as_str(), r.volume, r.scale), ("A#1", 60, 150));
        let r = reset(&cur, None);
        assert_eq!((r.player.as_str(), r.volume, r.scale), ("A#1", 60, 100));
    }

    #[test]
    fn only_audio_data_urls_are_kept() {
        assert!(valid_sound("data:audio/ogg;base64,T2dnUw=="));
        assert!(!valid_sound("data:text/html;base64,PGI+"));
        assert!(!valid_sound("data:audio/ogg;base64,<script>"));
        assert!(!valid_sound("https://x"));
    }

    #[test]
    fn old_sound_names_fall_back_to_the_new_defaults() {
        let s = Settings { sound_up: "steel".into(), sound_down: "soft".into(), ..Default::default() }.clean();
        assert_eq!((s.sound_up.as_str(), s.sound_down.as_str()), ("rhea", "titan"));
    }

    #[test]
    fn unknown_fields_and_missing_fields_are_fine() {
        let s: Settings = serde_json::from_str(r#"{"player":"A#1","future":1}"#).unwrap();
        assert_eq!(s.player, "A#1");
        assert!(s.overlay);
    }

    #[test]
    fn updates_only_after_a_yes() {
        let new = Settings::default();
        assert!(!new.auto_update && !new.update_asked);
        let old: Settings = serde_json::from_str(r#"{"player":"A#1"}"#).unwrap();
        assert!(old.auto_update && old.update_asked, "who had it before keeps it");
        let no = Settings { update_asked: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&no).unwrap()).unwrap();
        assert!(!back.auto_update && back.update_asked);
        assert!(reset(&no, None).update_asked && !reset(&no, None).auto_update && reset(&old, None).auto_update);
    }
}
