//! THE FINALS game settings ("Game settings" tab). The same editor as Floppa Boost
//! (KianFloppa/floppa-boost, src/finals_settings.rs, the original: change it there first, then copy the
//! `Kind` / `Def` / `defs()` / `Ini` parts here unchanged).
//! Edits only the game's own menu settings file (GameUserSettings.ini): never Engine.ini, never the running
//! game (it reads the file only when it starts). A backup is written before every save; "my settings" keeps
//! the player's own values to put back after a patch resets them.

use serde_json::{Value, json};
use std::path::PathBuf;

pub enum Kind {
    /// 0 Low .. 3 Epic (the game's quality steps)
    Level,
    Bool,
    /// typed number between min and max; `float` = written like the game does ("165.000000")
    Number { min: f64, max: f64, float: bool },
    /// 0 Fullscreen, 1 Borderless Fullscreen, 2 Windowed
    Window,
    /// a word in the file: (word, name in the menu). Only words that are known to be right.
    Choice(&'static [(&'static str, &'static str)]),
    /// Like Choice, for words that Embark renames with new versions (FSR2, FSR3, FSR): the known ones, plus every word
    /// this player's own file has had (learn()). Only words the game takes for sure are ever written.
    Words(&'static [(&'static str, &'static str)]),
}

pub struct Def {
    pub section: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub kind: Kind,
    /// other keys the game keeps equal to this one
    pub also: &'static [&'static str],
}

/// Names differ between versions of the game, so these are only offered and written when the player's file has them.
const ONLY_IF_THERE: &[&str] = &["RTXGIQuality", "RTXGIResolutionQuality", "MotionBlurMode", "MotionBlurEnabled", "bUseDynamicResolution", "bUseHDRDisplayOutput"];

/// The menu's "In-Game Performance Overlay": its exact name in the file is not documented, so it is looked up.
const PERF_OVERLAY: &str = "@PerformanceOverlay";

/// The menu's "Resolution Scaling Method"
const UPSCALER: &str = "ResolutionScalingMethod";
/// The game picks an upscaler by itself unless this is True
const UPSCALER_BY_USER: &str = "bResolutionScalingMethodSelectedByUser";
const MODES: &[(&str, &str)] = &[("Quality", "Quality"), ("Balanced", "Balanced"), ("Performance", "Performance")];

fn words_path() -> PathBuf {
    data_dir().join("words.txt")
}

fn seen() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(words_path()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn is_word(v: &str) -> bool {
    v.len() <= 40 && v.starts_with(|c: char| c.is_ascii_alphabetic()) && v.chars().all(|c| c.is_ascii_alphanumeric())
}

/// (word, name) of a Words setting, always in the same order: the known ones, then the player's own as they came.
fn words(d: &Def) -> Vec<(String, String)> {
    let Kind::Words(known) = d.kind else { return vec![] };
    let mut all: Vec<(String, String)> = known.iter().map(|(w, n)| (w.to_string(), n.to_string())).collect();
    for (k, w) in seen() {
        if k == d.key && !all.iter().any(|(a, _)| a.eq_ignore_ascii_case(&w)) {
            let name = nice(&w);
            all.push((w, name));
        }
    }
    all
}

fn nice(w: &str) -> String {
    let u = w.to_ascii_uppercase();
    if let Some(n) = u.strip_prefix("FSR") {
        return format!("AMD FSR {n}").trim_end().to_string();
    }
    match u.as_str() {
        "DLSS" => "NVIDIA DLSS".into(),
        "NATIVEAA" => "Native AA".into(),
        "ANTIALIASING" => "Anti-Aliasing (full resolution)".into(),
        "ULTRAPERFORMANCE" => "Ultra Performance".into(),
        "ULTRAQUALITY" => "Ultra Quality".into(),
        _ => w.to_string(),
    }
}

/// Notes the words the game itself wrote, from its file now and from the backups.
fn learn(ini: &Ini) {
    let (mut all, before) = (seen(), seen().len());
    let old: Vec<Ini> = if before == 0 { backups().iter().filter_map(|b| Ini::load(b)).collect() } else { vec![] };
    for d in defs() {
        let Kind::Words(known) = d.kind else { continue };
        for i in old.iter().chain([ini]) {
            let Some(w) = read(i, &d).filter(|w| is_word(w)) else { continue };
            if !known.iter().any(|(k, _)| k.eq_ignore_ascii_case(&w)) && !all.iter().any(|(k, v)| k == d.key && v.eq_ignore_ascii_case(&w)) {
                all.push((d.key.to_string(), w));
            }
        }
    }
    if all.len() > before && std::fs::create_dir_all(data_dir()).is_ok() {
        let _ = std::fs::write(words_path(), all.iter().map(|(k, v)| format!("{k}={v}\n")).collect::<String>());
    }
}

/// While the game runs it saves each change of its menu at once: every word it writes is worth knowing.
pub fn learn_now() {
    if let Some(i) = Ini::load(&path()) {
        learn(&i);
    }
}

/// The setting's name in this file (None: the player's game does not have it).
fn name_in(ini: &Ini, d: &Def) -> Option<String> {
    if d.key == PERF_OVERLAY {
        return ini.entries(d.section).into_iter().map(|(k, _)| k).find(|k| {
            let k = k.to_lowercase();
            k.contains("overlay") && (k.contains("perf") || k.contains("stat"))
        });
    }
    (!(ONLY_IF_THERE.contains(&d.key) || matches!(d.kind, Kind::Words(_))) || ini.get(d.section, d.key).is_some()).then(|| d.key.to_string())
}

fn read(ini: &Ini, d: &Def) -> Option<String> {
    ini.get(d.section, &name_in(ini, d)?)
}

fn offered(ini: &Ini, d: &Def) -> bool {
    match (&d.kind, read(ini, d)) {
        // a number where a word is expected: another version of the game, so hands off
        (Kind::Choice(_), Some(v)) => !v.is_empty() && v.chars().all(|c| c.is_ascii_alphabetic()),
        (Kind::Words(_), Some(v)) => is_word(&v),
        (_, _) => name_in(ini, d).is_some(),
    }
}

/// What the game notes for itself (window place, benchmark, file version): not a setting of the player.
fn housekeeping(key: &str) -> bool {
    let k = key.to_lowercase();
    ["last", "window", "desired", "preferred"].iter().any(|p| k.starts_with(p)) || k.ends_with("version") || k.contains("benchmark")
}

/// The rest of the menu's settings in the file (DLSS model, and whatever a new season adds): not changed one
/// by one here, but kept by the lock and by "my settings".
fn others(ini: &Ini) -> Vec<(String, String)> {
    let mine: Vec<String> = defs().iter().filter(|d| d.section == EM).flat_map(|d| {
        let mut v: Vec<String> = d.also.iter().map(|a| a.to_lowercase()).collect();
        v.extend(name_in(ini, d).map(|n| n.to_lowercase()));
        v
    }).collect();
    ini.entries(EM).into_iter().filter(|(k, _)| !housekeeping(k) && !mine.contains(&k.to_lowercase())).collect()
}

const SG: &str = "ScalabilityGroups";
const EM: &str = "/Script/EmbarkUserSettings.EmbarkGameUserSettings";

pub fn defs() -> Vec<Def> {
    let lvl = |key, label| Def { section: SG, key, label, group: "Quality", kind: Kind::Level, also: &[] };
    vec![
        Def { section: EM, key: "FullscreenMode", label: "Window Mode", group: "Display", kind: Kind::Window, also: &["LastConfirmedFullscreenMode", "PreferredFullscreenMode"] },
        Def { section: EM, key: "ResolutionSizeX", label: "Display width", group: "Display", kind: Kind::Number { min: 640.0, max: 7680.0, float: false }, also: &["LastUserConfirmedResolutionSizeX"] },
        Def { section: EM, key: "ResolutionSizeY", label: "Display height", group: "Display", kind: Kind::Number { min: 360.0, max: 4320.0, float: false }, also: &["LastUserConfirmedResolutionSizeY"] },
        Def { section: EM, key: "bUseVSync", label: "VSync", group: "Display", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "bUseHDRDisplayOutput", label: "HDR", group: "Display", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "bAntiLag2Enabled", label: "AMD Anti-Lag 2", group: "Display", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "FrameRateLimit", label: "Frame Rate Limit (0 = no limit)", group: "Display", kind: Kind::Number { min: 0.0, max: 1000.0, float: true }, also: &[] },
        Def { section: EM, key: UPSCALER, label: "Resolution Scaling Method", group: "Resolution scaling", kind: Kind::Words(&[("TAAU", "TAAU"), ("XeSS", "Intel XeSS")]), also: &[] },
        Def { section: EM, key: "FSRMode", label: "AMD FSR Quality", group: "Resolution scaling", kind: Kind::Words(MODES), also: &[] },
        Def { section: EM, key: "DLSSMode", label: "NVIDIA DLSS Quality", group: "Resolution scaling", kind: Kind::Words(&[("Auto", "Auto"), ("Quality", "Quality"), ("Balanced", "Balanced"), ("Performance", "Performance")]), also: &[] },
        Def { section: EM, key: "XeSSMode", label: "Intel XeSS Quality", group: "Resolution scaling", kind: Kind::Words(MODES), also: &[] },
        Def { section: EM, key: "FSRFrameGenerationMode", label: "AMD FSR Frame Generation", group: "Resolution scaling", kind: Kind::Words(&[("Off", "Off"), ("On", "On")]), also: &[] },
        Def { section: SG, key: "sg.ResolutionQuality", label: "Upscaled Resolution (%)", group: "Resolution scaling", kind: Kind::Number { min: 25.0, max: 100.0, float: false }, also: &[] },
        Def { section: EM, key: "bUseDynamicResolution", label: "Dynamic resolution", group: "Resolution scaling", kind: Kind::Bool, also: &[] },
        lvl("sg.ViewDistanceQuality", "View Distance"),
        lvl("sg.AntiAliasingQuality", "Anti-Aliasing"),
        lvl("sg.ShadowQuality", "Shadows"),
        lvl("sg.PostProcessQuality", "Post-Processing"),
        lvl("sg.TextureQuality", "Texture"),
        lvl("sg.EffectsQuality", "Effects"),
        lvl("sg.ReflectionQuality", "Reflections"),
        lvl("sg.FoliageQuality", "Foliage"),
        // the menu's two lighting settings (sg.GlobalIlluminationQuality below is something else)
        Def { section: EM, key: "RTXGIQuality", label: "NVIDIA RTX Global Illumination", group: "Quality", also: &[],
            kind: Kind::Choice(&[("Static", "Static"), ("DynamicLow", "Dynamic - Low"), ("DynamicMedium", "Dynamic - Medium"), ("DynamicHigh", "Dynamic - High")]) },
        Def { section: EM, key: "RTXGIResolutionQuality", label: "Global Illumination Resolution", group: "Quality", kind: Kind::Level, also: &[] },
        Def { section: EM, key: "LensDistortionEnabled", label: "Lens distortion", group: "Graphics", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "MotionBlurMode", label: "Motion blur", group: "Graphics", kind: Kind::Choice(&[("Off", "Off")]), also: &[] },
        Def { section: EM, key: "MotionBlurEnabled", label: "Motion blur", group: "Graphics", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "MotionBlurScale", label: "Motion blur intensity (%)", group: "Graphics", kind: Kind::Number { min: 0.0, max: 100.0, float: true }, also: &[] },
        Def { section: "/script/engine.inputsettings", key: "bEnableMouseSmoothing", label: "Mouse smoothing", group: "Input", kind: Kind::Bool, also: &[] },
        Def { section: "/script/engine.inputsettings", key: "bViewAccelerationEnabled", label: "View acceleration", group: "Not in the game's menu", kind: Kind::Bool, also: &[] },
        Def { section: "/script/engine.inputsettings", key: "bRawInputEnabled", label: "Raw mouse input (community report)", group: "Not in the game's menu", kind: Kind::Bool, also: &[] },
        Def { section: SG, key: "sg.GlobalIlluminationQuality", label: "Global Illumination (engine)", group: "Not in the game's menu", kind: Kind::Level, also: &[] },
        Def { section: SG, key: "sg.ShadingQuality", label: "Shading", group: "Not in the game's menu", kind: Kind::Level, also: &[] },
        Def { section: SG, key: "sg.LandscapeQuality", label: "Landscape", group: "Not in the game's menu", kind: Kind::Level, also: &[] },
        Def { section: EM, key: "bIdleEnergySavingEnabled", label: "Idle Energy Saving", group: "Energy saving", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: "bInactiveWindowEnergySavingEnabled", label: "Inactive Window Energy Saving", group: "Energy saving", kind: Kind::Bool, also: &[] },
        Def { section: EM, key: PERF_OVERLAY, label: "In-Game Performance Overlay", group: "Advanced", kind: Kind::Words(&[("Detailed", "Detailed")]), also: &[] },
    ]
}


/// THE FINALS on Steam (also the Proton prefix name on Linux).
const STEAM_APP: &str = "2073850";

/// The settings file. Windows: %LOCALAPPDATA%. Linux: inside the Proton prefix of the Steam library THE FINALS is in.
pub fn path() -> PathBuf {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(r"Discovery\Saved\Config\WindowsClient\GameUserSettings.ini");
    }
    let tail = "pfx/drive_c/users/steamuser/AppData/Local/Discovery/Saved/Config/WindowsClient/GameUserSettings.ini";
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut steams = vec![
        home.join(".steam/steam"),
        home.join(".local/share/Steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ];
    // other Steam libraries (another drive) are listed in libraryfolders.vdf
    for s in steams.clone() {
        if let Ok(vdf) = std::fs::read_to_string(s.join("steamapps/libraryfolders.vdf")) {
            for line in vdf.lines() {
                let l = line.trim();
                if let Some(rest) = l.strip_prefix("\"path\"") {
                    let p = rest.trim().trim_matches('"').replace("\\\\", "/");
                    if !p.is_empty() {
                        steams.push(PathBuf::from(p));
                    }
                }
            }
        }
    }
    let candidates: Vec<PathBuf> = steams.iter().map(|s| s.join("steamapps/compatdata").join(STEAM_APP).join(tail)).collect();
    newest(&candidates).unwrap_or_else(|| candidates[0].clone())
}

/// The file changed last: with several Steam libraries, that is the one the game really uses.
fn newest(all: &[PathBuf]) -> Option<PathBuf> {
    all.iter().filter_map(|p| Some((std::fs::metadata(p).ok()?.modified().ok()?, p))).max_by_key(|(t, _)| *t).map(|(_, p)| p.clone())
}

pub(crate) fn data_dir() -> PathBuf {
    crate::settings::config_dir().join("game-settings")
}

fn mine_path() -> PathBuf {
    data_dir().join("my-settings.ini")
}

/// The file as lines, so everything we don't know stays exactly as it was.
#[derive(Clone, Default)]
pub struct Ini {
    pub lines: Vec<String>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        Ini { lines: text.lines().map(|l| l.to_string()).collect() }
    }
    pub fn load(p: &std::path::Path) -> Option<Ini> {
        std::fs::read_to_string(p).ok().map(|t| Ini::parse(t.trim_start_matches('\u{feff}')))
    }
    fn section_range(&self, section: &str) -> Option<(usize, usize)> {
        let head = format!("[{}]", section.to_lowercase());
        let start = self.lines.iter().position(|l| l.trim().to_lowercase() == head)?;
        let end = self.lines[start + 1..].iter().position(|l| l.trim().starts_with('[')).map_or(self.lines.len(), |e| start + 1 + e);
        Some((start, end))
    }
    pub fn entries(&self, section: &str) -> Vec<(String, String)> {
        let Some((s, e)) = self.section_range(section) else { return vec![] };
        self.lines[s + 1..e].iter().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()
    }
    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        let (s, e) = self.section_range(section)?;
        self.lines[s + 1..e].iter().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim().eq_ignore_ascii_case(key)).then(|| v.trim().to_string())
        })
    }
    pub fn set(&mut self, section: &str, key: &str, val: &str) {
        let line = format!("{key}={val}");
        match self.section_range(section) {
            Some((s, e)) => {
                if let Some(i) = (s + 1..e).find(|&i| self.lines[i].split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))) {
                    self.lines[i] = line;
                } else {
                    // after the last non-empty line of the section
                    let mut at = e;
                    while at > s + 1 && self.lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    self.lines.insert(at, line);
                }
            }
            None => {
                self.lines.push(String::new());
                self.lines.push(format!("[{section}]"));
                self.lines.push(line);
            }
        }
    }
    pub fn text(&self) -> String {
        let mut t = self.lines.join("\r\n");
        t.push_str("\r\n");
        t
    }
}

/// value in the form the game writes
pub fn format(d: &Def, v: f64) -> String {
    match d.kind {
        Kind::Number { float: true, .. } => format!("{v:.6}"),
        Kind::Bool => if v != 0.0 { "True".into() } else { "False".into() },
        Kind::Choice(all) => all[(v.max(0.0) as usize).min(all.len() - 1)].0.into(),
        Kind::Words(_) => {
            let all = words(d);
            all[(v.max(0.0) as usize).min(all.len() - 1)].0.clone()
        }
        _ => format!("{}", v.round() as i64),
    }
}

pub fn value(d: &Def, raw: &str) -> Option<f64> {
    match d.kind {
        Kind::Bool => Some(if raw.eq_ignore_ascii_case("true") { 1.0 } else { 0.0 }),
        Kind::Choice(all) => all.iter().position(|(w, _)| w.eq_ignore_ascii_case(raw)).map(|i| i as f64),
        Kind::Words(_) => words(d).iter().position(|(w, _)| w.eq_ignore_ascii_case(raw)).map(|i| i as f64),
        _ => raw.parse().ok(),
    }
}

/// (label, old value, new value) for every setting of the player that differs. What this game does not have is left out.
pub fn diff(cur: &Ini, want: &Ini) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = defs()
        .into_iter()
        .filter_map(|d| {
            let w = read(want, &d)?;
            name_in(cur, &d)?;
            let c = read(cur, &d).unwrap_or_default();
            (c != w).then(|| (d.label.to_string(), c, w))
        })
        .collect();
    let now = others(cur);
    for (k, w) in others(want) {
        if let Some((_, c)) = now.iter().find(|(n, _)| *n == k)
            && *c != w
        {
            out.push((k, c.clone(), w));
        }
    }
    out
}

/// copies only the player's settings from `from` into `into` (keeps the game's own version and cache lines). `all`: also
/// into a file that does not have them yet (our own copies).
fn merge(into: &mut Ini, from: &Ini, all: bool) {
    for d in defs() {
        let Some(v) = read(from, &d) else { continue };
        let Some(name) = name_in(into, &d).or_else(|| if all { name_in(from, &d) } else { None }) else { continue };
        into.set(d.section, &name, &v);
        for a in d.also {
            into.set(d.section, a, &v);
        }
    }
    let there = others(into);
    for (k, v) in others(from) {
        if all || there.iter().any(|(n, _)| *n == k) {
            into.set(EM, &k, &v);
        }
    }
}


pub fn is_locked() -> bool {
    std::fs::metadata(path()).is_ok_and(|m| m.permissions().readonly())
}

/// Read-only on/off. Locked, the game can't overwrite the file when it closes (and can't save changes
/// made in its own menu either).
pub fn set_locked(on: bool) -> Result<(), String> {
    let p = path();
    let mut perm = std::fs::metadata(&p).map_err(|e| e.to_string())?.permissions();
    #[cfg(unix)]
    {
        // only our own user may write again after unlocking (set_readonly(false) would let everyone)
        use std::os::unix::fs::PermissionsExt as _;
        let mode = perm.mode();
        perm.set_mode(if on { mode & !0o222 } else { mode | 0o200 });
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(on);
    std::fs::set_permissions(&p, perm).map_err(|e| e.to_string())?;
    // some drives take the change without keeping it
    if is_locked() == on { Ok(()) } else { Err(if on { "This drive can't lock files.".into() } else { "The file could not be unlocked.".into() }) }
}

/// The values that have to be in the file after the game closed: while it is locked, or after a save during a match.
fn keep_path() -> PathBuf {
    data_dir().join("keep.ini")
}

fn known(ini: &Ini) -> Ini {
    let mut k = Ini::default();
    merge(&mut k, ini, true);
    k
}

/// The lock switch. Read-only alone does not stop a game that replaces the whole file, so the values are kept too
/// and guard() puts them back.
pub fn lock(on: bool) -> Result<(), String> {
    let _ = std::fs::remove_file(data_dir().join("lock-until-closed"));
    if on {
        let ini = Ini::load(&path()).ok_or("The settings file was not found.")?;
        std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
        std::fs::write(keep_path(), known(&ini).text()).map_err(|e| e.to_string())?;
    } else {
        let _ = std::fs::remove_file(keep_path());
    }
    set_locked(on)
}

/// While the game is closed: puts the kept values back if the game changed them, and ends a lock that was only for
/// the running match. True when something had to be put back.
pub fn guard() -> bool {
    let once = data_dir().join("lock-until-closed");
    let Some(keep) = Ini::load(&keep_path()) else { return auto_unlock() };
    if running() {
        return false;
    }
    let Some(mut cur) = Ini::load(&path()) else { return false };
    let changed = !diff(&cur, &keep).is_empty();
    if changed {
        merge(&mut cur, &keep, false);
        if set_locked(false).is_err() || std::fs::write(path(), cur.text()).is_err() {
            return false;
        }
    }
    if once.exists() {
        let _ = std::fs::remove_file(&once);
        let _ = std::fs::remove_file(keep_path());
        let _ = set_locked(false);
    } else if !is_locked() {
        let _ = set_locked(true);
    }
    changed
}

pub(crate) fn running() -> bool {
    crate::system::game_pid().is_some()
}

/// Copies the content only: fs::copy would also copy the lock (read-only) to the backup.
fn back_up(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    std::fs::read(from).and_then(|b| std::fs::write(to, b)).map_err(|e| format!("backup failed: {e}"))
}

/// Writes the settings file after a backup of the current one (the very first is kept forever, plus the
/// last 10). Returns true when the game was running: then the file is locked until the game closes, so it
/// can't overwrite the new values, which apply on its next start.
pub fn save(ini: &Ini) -> Result<bool, String> {
    let run = running();
    let p = path();
    let dir = data_dir().join("backups");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if p.exists() {
        let first = dir.join("GameUserSettings-original.ini");
        if !first.exists() {
            back_up(&p, &first)?;
        }
        let named = |t| dir.join(format!("GameUserSettings-{t}.ini"));
        let mut stamp = crate::watch::now_s();
        while named(stamp).exists() {
            stamp += 1; // two saves in one second: both can be undone
        }
        back_up(&p, &named(stamp))?;
        let mut old = backups();
        while old.len() > 10 {
            let _ = std::fs::remove_file(old.remove(0));
        }
    } else {
        return Err("The settings file was not found. Start THE FINALS once, then try again.".into());
    }
    let was_locked = is_locked();
    if was_locked {
        set_locked(false)?;
    }
    let once = data_dir().join("lock-until-closed");
    let stays = was_locked && !once.exists(); // locked by the switch, not only until the game closes
    let r = std::fs::write(&p, ini.text()).map_err(|e| e.to_string());
    // read it back: "saved" is only said when the values are really in the file
    let r = r.and_then(|_| match Ini::load(&p) {
        Some(now) if diff(&now, ini).is_empty() => Ok(()),
        _ => Err("The values did not arrive in the settings file.".into()),
    });
    if r.is_ok() && (stays || run) {
        let _ = std::fs::write(keep_path(), known(ini).text());
    }
    if run && !stays {
        let _ = std::fs::write(&once, "1");
    }
    // the values are saved either way; guard() puts them back should the lock not hold
    if stays || run {
        let _ = set_locked(true);
    }
    r.map(|_| run)
}

/// Removes a lock that a save during a match set, once the game is closed (by versions before 1.4.0, without kept values).
fn auto_unlock() -> bool {
    let flag = data_dir().join("lock-until-closed");
    if !flag.exists() || running() {
        return false;
    }
    let _ = std::fs::remove_file(&flag);
    if is_locked() {
        let _ = set_locked(false);
    }
    false
}

fn backups() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(data_dir().join("backups"))
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| !p.to_string_lossy().ends_with("original.ini")).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Everything the "Game settings" tab shows.
pub fn state() -> Value {
    let p = path();
    let ini = Ini::load(&p);
    let meta = std::fs::metadata(&p).ok();
    if let Some(i) = &ini {
        learn(i);
    }
    let mine = Ini::load(&mine_path());
    let values = |i: &Ini| -> serde_json::Map<String, Value> {
        defs().iter().filter_map(|d| read(i, d).and_then(|r| value(d, &r)).map(|v| (d.key.to_string(), json!(v)))).collect()
    };
    let defs: Vec<Value> = defs()
        .iter()
        .filter(|d| ini.as_ref().is_some_and(|i| offered(i, d)))
        .map(|d| {
            let (kind, min, max) = match d.kind {
                Kind::Level => ("level", 0.0, 3.0),
                Kind::Bool => ("bool", 0.0, 1.0),
                Kind::Number { min, max, .. } => ("number", min, max),
                Kind::Window => ("window", 0.0, 2.0),
                Kind::Choice(all) => ("choice", 0.0, all.len() as f64 - 1.0),
                Kind::Words(_) => ("choice", 0.0, words(d).len() as f64 - 1.0),
            };
            let options: Vec<String> = match d.kind {
                Kind::Choice(all) => all.iter().map(|(_, n)| n.to_string()).collect(),
                Kind::Words(_) => words(d).into_iter().map(|(_, n)| n).collect(),
                _ => vec![],
            };
            json!({"options": options, "key": d.key, "label": d.label, "group": d.group, "kind": kind, "min": min, "max": max})
        })
        .collect();
    let differ: Vec<Value> = match (&ini, &mine) {
        (Some(cur), Some(m)) => diff(cur, m).into_iter().map(|(l, c, w)| json!({"label": l, "now": c, "mine": w})).collect(),
        _ => vec![],
    };
    json!({
        "found": ini.is_some(),
        "path": p.display().to_string(),
        "running": running(),
        "locked": is_locked(),
        "minutes": meta.and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() / 60),
        "defs": defs,
        "values": ini.as_ref().map(values).unwrap_or_default(),
        "mine": mine.is_some(),
        "differ": differ,
        "backups": backups().len(),
        "others": ini.as_ref().map(others).unwrap_or_default(),
        "linux": linux(),
        "keybinds": crate::keybinds::state(),
    })
}

/// Saves the values from the settings page (only known keys, each checked against its range).
pub fn save_values(vals: &serde_json::Map<String, Value>) -> Result<bool, String> {
    learn_now();
    let mut ini = Ini::load(&path()).ok_or("The settings file was not found. Start THE FINALS once, then try again.")?;
    for d in defs() {
        let Some(v) = vals.get(d.key).and_then(|v| v.as_f64()) else { continue };
        if !offered(&ini, &d) {
            continue;
        }
        let (lo, hi) = match d.kind {
            Kind::Level => (0.0, 3.0),
            Kind::Bool => (0.0, 1.0),
            Kind::Number { min, max, .. } => (min, max),
            Kind::Window => (0.0, 2.0),
            Kind::Choice(all) => (0.0, all.len() as f64 - 1.0),
            Kind::Words(_) => (0.0, words(&d).len() as f64 - 1.0),
        };
        let v = v.clamp(lo, hi);
        let s = format(&d, v);
        let Some(name) = name_in(&ini, &d) else { continue };
        if d.key == UPSCALER && ini.get(EM, UPSCALER).as_deref() != Some(s.as_str()) && ini.get(EM, UPSCALER_BY_USER).is_some() {
            ini.set(EM, UPSCALER_BY_USER, "True");
        }
        ini.set(d.section, &name, &s);
        for a in d.also {
            ini.set(d.section, a, &s);
        }
    }
    save(&ini)
}

/// One line for the "THE FINALS detected" pop-up: does the game start with the player's saved set? None: nothing saved.
pub fn start_line() -> Option<String> {
    let (cur, mine) = (Ini::load(&path())?, Ini::load(&mine_path())?);
    Some(match diff(&cur, &mine).len() {
        0 => "Game settings: just as you saved them".into(),
        1 => "Game settings: 1 is not as you saved it".into(),
        n => format!("Game settings: {n} are not as you saved them"),
    })
}

const FLOPPAOS_AMD: &str = "/usr/bin/floppaos-amd";

/// Linux with an AMD card: what the "FSR 4 on Linux" card needs. This app never changes Steam or Proton: on FloppaOS that is
/// the job of its AMD graphics page, elsewhere the player's own launch options, so nothing can overwrite anything.
fn linux() -> Value {
    if !cfg!(target_os = "linux") {
        return Value::Null;
    }
    let amd = std::fs::read_dir("/sys/class/drm").is_ok_and(|r| {
        r.flatten().any(|e| std::fs::read_to_string(e.path().join("device/vendor")).is_ok_and(|v| v.trim() == "0x1002"))
    });
    if !amd {
        return Value::Null;
    }
    json!({"floppaos": std::path::Path::new(FLOPPAOS_AMD).exists()})
}

/// Opens FloppaOS's AMD graphics page.
pub fn open_amd() -> Result<(), String> {
    let mut c = std::process::Command::new(FLOPPAOS_AMD).spawn().map_err(|_| "AMD graphics could not be opened.".to_string())?;
    std::thread::spawn(move || c.wait());
    Ok(())
}

pub fn save_mine() -> Result<(), String> {
    let ini = Ini::load(&path()).ok_or("The settings file was not found.")?;
    std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
    std::fs::write(mine_path(), known(&ini).text()).map_err(|e| e.to_string())
}

pub fn apply_mine() -> Result<bool, String> {
    let mine = Ini::load(&mine_path()).ok_or("No saved settings yet.")?;
    let mut ini = Ini::load(&path()).ok_or("The settings file was not found.")?;
    merge(&mut ini, &mine, false);
    save(&ini)
}

/// Puts the newest backup back ("Undo last save").
pub fn undo() -> Result<bool, String> {
    let last = backups().pop().ok_or("No backup yet.")?;
    let ini = Ini::load(&last).ok_or("The backup could not be read.")?;
    let r = save(&ini);
    let _ = std::fs::remove_file(&last);
    // save() made a new backup of what we just replaced; drop it too, so Undo walks back in time
    if let Some(newest) = backups().pop() {
        let _ = std::fs::remove_file(newest);
    }
    r
}

pub fn open_folder() {
    if let Some(dir) = path().parent() {
        crate::system::open_path(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ini_keeps_unknown_lines_and_sets_values() {
        let mut i = Ini::parse("[ScalabilityGroups]\r\nsg.ShadowQuality=3\r\n\r\n[Other]\r\nFoo=1");
        i.set("ScalabilityGroups", "sg.ShadowQuality", "0");
        i.set("ScalabilityGroups", "sg.TextureQuality", "2");
        assert_eq!(i.get("ScalabilityGroups", "sg.ShadowQuality").as_deref(), Some("0"));
        assert_eq!(i.get("ScalabilityGroups", "sg.TextureQuality").as_deref(), Some("2"));
        assert_eq!(i.get("Other", "Foo").as_deref(), Some("1"));
    }
    #[cfg(unix)]
    #[test]
    fn linux_file_lock_and_guard() {
        let home = std::env::temp_dir().join(format!("fd-gs-{}", std::process::id()));
        let of = |steam: &str| home.join(steam).join("steamapps/compatdata/2073850/pfx/drive_c/users/steamuser/AppData/Local/Discovery/Saved/Config/WindowsClient/GameUserSettings.ini");
        let old = of("old");
        let file = of(".local/share/Steam");
        let start = "[ScalabilityGroups]\r\nsg.ShadowQuality=3\r\n\r\n[/Script/EmbarkUserSettings.EmbarkGameUserSettings]\r\nFrameRateLimit=165.000000\r\nVersion=7\r\n";
        for f in [&old, &file] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, start).unwrap();
        }
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(newest(&[old.clone(), home.join("none"), file.clone()]), Some(file.clone()));
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::remove_var("XDG_CONFIG_HOME");
        }
        assert_eq!(path(), file);
        let get = |k: &str| Ini::load(&file).unwrap().get(SG, k);
        let low: serde_json::Map<String, Value> = serde_json::from_value(json!({"sg.ShadowQuality": 0, "bRawInputEnabled": 1})).unwrap();
        assert_eq!(save_values(&low), Ok(false));
        assert_eq!(get("sg.ShadowQuality").as_deref(), Some("0"));
        assert_eq!(Ini::load(&file).unwrap().get("/script/engine.inputsettings", "bRawInputEnabled").as_deref(), Some("True"));
        assert!(std::fs::read_to_string(&file).unwrap().contains("Version=7"));
        // locked, and the game replaces the whole file anyway
        lock(true).unwrap();
        assert!(is_locked());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, start.replace("Version=7", "Version=8")).unwrap();
        assert!(!is_locked());
        assert!(guard());
        assert_eq!(get("sg.ShadowQuality").as_deref(), Some("0"));
        assert!(is_locked() && std::fs::read_to_string(&file).unwrap().contains("Version=8"));
        assert!(!guard());
        // saving while locked keeps the lock and the new value
        let mid: serde_json::Map<String, Value> = serde_json::from_value(json!({"sg.ShadowQuality": 1})).unwrap();
        assert_eq!(save_values(&mid), Ok(false));
        assert!(is_locked() && !guard());
        lock(false).unwrap();
        assert!(!is_locked() && !guard());
        assert_eq!(get("sg.ShadowQuality").as_deref(), Some("1"));
        // words and version-dependent names: written only where the file has them
        let gi: serde_json::Map<String, Value> = serde_json::from_value(json!({"RTXGIQuality": 0, "RTXGIResolutionQuality": 0, "MotionBlurMode": 0})).unwrap();
        save_values(&gi).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("RTXGI"));
        std::fs::write(&file, start.replace("Version=7", "RTXGIQuality=DynamicHigh\r\nRTXGIResolutionQuality=3\r\nVersion=7")).unwrap();
        assert_eq!(state()["values"]["RTXGIQuality"], json!(3.0));
        save_values(&gi).unwrap();
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.contains("RTXGIQuality=Static\r\nRTXGIResolutionQuality=0\r\n") && !t.contains("MotionBlurMode"));
        // the upscaler: this game's own words are learned, a word it never wrote is never offered, and nothing new is added
        let find = |k: &str| state()["defs"].as_array().unwrap().iter().find(|d| d["key"] == k).cloned();
        assert!(find("ResolutionScalingMethod").is_none() && find("FSRMode").is_none());
        std::fs::write(&file, start.replace("Version=7", "ResolutionScalingMethod=FSR\r\nbResolutionScalingMethodSelectedByUser=False\r\nFSRMode=NativeAA\r\nVersion=7")).unwrap();
        assert_eq!(find("ResolutionScalingMethod").unwrap()["options"], json!(["TAAU", "Intel XeSS", "AMD FSR"]));
        assert_eq!(find("FSRMode").unwrap()["options"], json!(["Quality", "Balanced", "Performance", "Native AA"]));
        assert_eq!(state()["values"]["FSRMode"], json!(3.0));
        save_values(&serde_json::from_value(json!({"ResolutionScalingMethod": 0, "FSRMode": 0, "XeSSMode": 0})).unwrap()).unwrap();
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.contains("ResolutionScalingMethod=TAAU\r\nbResolutionScalingMethodSelectedByUser=True\r\nFSRMode=Quality\r\n") && !t.contains("XeSSMode"));
        save_values(&serde_json::from_value(json!({"ResolutionScalingMethod": 2})).unwrap()).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("ResolutionScalingMethod=FSR\r\n"));
        std::fs::write(&file, start.replace("Version=7", "FSRMode=2\r\nVersion=7")).unwrap();
        assert!(find("FSRMode").is_none());
        // the performance overlay under whatever name this game gives it, the upscaler kept as it is, all of it put back
        std::fs::write(&file, start.replace("Version=7", "PerfOverlayMode=Off\r\nResolutionScalingMethod=FSR9\r\nLastX=1\r\nVersion=7")).unwrap();
        assert_eq!(start_line(), None);
        save_mine().unwrap();
        assert_eq!(start_line().unwrap(), "Game settings: just as you saved them");
        save_values(&serde_json::from_value(json!({"@PerformanceOverlay": 0})).unwrap()).unwrap();
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.contains("PerfOverlayMode=Detailed") && !t.contains('@'));
        assert_eq!(find("@PerformanceOverlay").unwrap()["options"], json!(["Detailed", "Off"]), "the word the game had before is offered");
        assert_eq!(start_line().unwrap(), "Game settings: 1 is not as you saved it");
        assert_eq!(state()["values"]["@PerformanceOverlay"], json!(0.0));
        assert_eq!(state()["others"], json!([]));
        lock(true).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, t.replace("FSR9", "TAAU").replace("Detailed", "Off").replace("LastX=1", "LastX=2")).unwrap();
        assert!(guard());
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.contains("FSR9") && t.contains("Detailed") && t.contains("LastX=2"));
        lock(false).unwrap();
        apply_mine().unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("PerfOverlayMode=Off"));
        // a number there: not touched
        std::fs::write(&file, start.replace("Version=7", "PerfOverlayMode=1")).unwrap();
        save_values(&serde_json::from_value(json!({"@PerformanceOverlay": 0})).unwrap()).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("PerfOverlayMode=1"));
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn values_are_written_like_the_game_writes_them() {
        let d = defs();
        let fps = d.iter().find(|d| d.key == "FrameRateLimit").unwrap();
        assert_eq!(format(fps, 167.0), "167.000000");
        let vs = d.iter().find(|d| d.key == "bUseVSync").unwrap();
        assert_eq!(format(vs, 1.0), "True");
        assert_eq!(value(vs, "False"), Some(0.0));
    }
}
