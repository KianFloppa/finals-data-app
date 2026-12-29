//! THE FINALS' key bindings (SaveGames\EmbarkSaveGameClientKeyBindings.sav): shows which keys were changed in the game,
//! and keeps whole copies of the file under names, to switch between them or get them back after a reset.
//!
//! Single keys can be changed too (keyfile.rs), but only of actions whose exact name the game has written itself at some time, and only
//! when the whole file is understood byte for byte. Everything only while the game is closed, and with a backup first.

use crate::keyfile::{self, Bind};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FILE: &str = "EmbarkSaveGameClientKeyBindings.sav";
const MOST: usize = 12;
/// Names the game wrote on Kian's PC (version 12.7). All others are learned from the player's own file
const ACTIONS: [&str; 6] = ["Skill", "Jump", "InspectWeapon", "CycleNextActiveItem", "CyclePrevActiveItem", "SpectatorSpeedDecrease"];

fn file() -> Option<PathBuf> {
    Some(crate::signals::save_dir()?.join(FILE))
}

/// The length-prefixed names in an Unreal save file, in order.
pub fn words(data: &[u8]) -> Vec<String> {
    let (mut words, mut i) = (vec![], 0);
    while i + 4 < data.len() {
        let n = i32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        if (2..=80).contains(&n) && i + 4 + n as usize <= data.len() && data[i + 3 + n as usize] == 0 {
            let w = &data[i + 4..i + 3 + n as usize];
            if w.iter().all(|c| (32..127).contains(c)) {
                words.push(String::from_utf8_lossy(w).to_string());
                i += 4 + n as usize;
                continue;
            }
        }
        i += 1;
    }
    words
}

/// (action, key) of every key changed in the game: ... ActionName, NameProperty, <action> ... KeyName, NameProperty, <key>
pub fn changed(data: &[u8]) -> Vec<(String, String)> {
    let words = words(data);
    let (mut out, mut action) = (vec![], None);
    for (k, w) in words.iter().enumerate() {
        match w.as_str() {
            "ActionName" => action = words.get(k + 2).cloned(),
            "KeyName" => {
                if let (Some(a), Some(key)) = (&action, words.get(k + 2)) {
                    let pair = (a.clone(), key.clone());
                    if !out.contains(&pair) {
                        out.push(pair);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// "IA_ToggleScoreboard" and "LeftControl" the way a person writes them: "Toggle Scoreboard", "Left Control"
pub fn nice(s: &str) -> String {
    let s = s.strip_prefix("IA_").or_else(|| s.strip_prefix("Input_")).unwrap_or(s);
    let c: Vec<char> = s.chars().map(|c| if c == '_' || c == '.' { ' ' } else { c }).collect();
    let mut out = String::new();
    for i in 0..c.len() {
        let next_low = c.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
        if i > 0 && c[i].is_ascii_uppercase() && (c[i - 1].is_ascii_lowercase() || c[i - 1].is_ascii_uppercase() && next_low) {
            out.push(' ');
        }
        if !(c[i] == ' ' && out.ends_with(' ')) {
            out.push(c[i]);
        }
    }
    out.trim().to_string()
}

/// A name that is safe as a file name on Windows and Linux.
fn clean(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(24).collect();
    let n = n.trim().to_string();
    // Windows keeps a few names for itself
    let taken = ["con", "prn", "aux", "nul"].contains(&n.to_lowercase().as_str()) || n.len() == 4 && ["com", "lpt"].contains(&n[..3].to_lowercase().as_str());
    if n.is_empty() || taken { Err("Give it a name, for example My keys.".into()) } else { Ok(n) }
}

struct Store {
    game: PathBuf,
    own: PathBuf,
}

impl Store {
    fn here() -> Result<Store, String> {
        Ok(Store { game: file().ok_or("THE FINALS' folder was not found.")?, own: crate::game_settings::data_dir().join("keybinds") })
    }
    fn profile(&self, name: &str) -> Result<PathBuf, String> {
        Ok(self.own.join(format!("{}.sav", clean(name)?)))
    }
    /// Every action whose name is known: from now, from saved and older files, and noted before
    fn actions(&self) -> Vec<String> {
        let notes = self.own.join("actions.txt");
        let noted = std::fs::read_to_string(&notes).unwrap_or_default();
        let mut all: Vec<String> = ACTIONS.iter().map(|a| a.to_string()).chain(noted.lines().map(String::from)).collect();
        let mut files = vec![self.game.clone()];
        files.extend(self.list(&self.own));
        files.extend(self.list(&self.own.join("backups")));
        for b in files.iter().filter_map(|f| keyfile::read(&std::fs::read(f).ok()?)).flatten() {
            if !all.contains(&b.action) {
                all.push(b.action);
            }
        }
        let new: String = all.iter().skip(ACTIONS.len()).map(|a| format!("{a}\n")).collect();
        if new != noted && std::fs::create_dir_all(&self.own).is_ok() {
            let _ = std::fs::write(&notes, new);
        }
        all
    }
    /// Other keys for one action. "keys": the names of keys it has now, or what the page saw being pressed; null: the game's standard
    fn set(&self, v: &Value, running: bool) -> Result<String, String> {
        if running {
            return Err("Close THE FINALS first. It would write its own keys over these.".into());
        }
        let action = v["action"].as_str().unwrap_or("");
        if !self.actions().iter().any(|a| a == action) {
            return Err("The app does not know this action yet. Change its key once in the game, then it can be changed here.".into());
        }
        let now = Store::read(&self.game)?;
        let has = keyfile::read(&now).unwrap_or_default();
        let keys = match v["keys"].as_array() {
            None => None,
            Some(k) => {
                let mut out: Vec<Bind> = vec![];
                for k in k.iter().filter_map(Value::as_str).take(4) {
                    let b = has.iter().find(|b| b.action == action && b.key == k && k != "None").cloned();
                    let b = b.or_else(|| keyfile::unreal(k).map(|key| Bind { action: action.into(), with: [false; 4], key })).ok_or("THE FINALS can't use this key.")?;
                    if !out.contains(&b) {
                        out.push(b);
                    }
                }
                Some(out)
            }
        };
        self.put(&keyfile::set(&now, action, keys.as_deref())?)?;
        Ok(format!("{} is changed for the next start of THE FINALS.", nice(action)))
    }
    fn list(&self, dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "sav")).collect();
        v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        v
    }
    fn read(p: &Path) -> Result<Vec<u8>, String> {
        let b = std::fs::read(p).map_err(|_| "The game has not saved any keys yet. Change one key in the game's settings first.".to_string())?;
        // every Unreal save file starts with these letters; anything else is damaged
        if b.starts_with(b"GVAS") { Ok(b) } else { Err("The key file looks damaged, so it was left alone.".into()) }
    }
    /// All or nothing: the game must never find half a file.
    fn write(p: &Path, b: &[u8]) -> Result<(), String> {
        let new = p.with_extension("new");
        std::fs::write(&new, b).and_then(|_| std::fs::rename(&new, p)).map_err(|e| e.to_string())?;
        if std::fs::read(p).is_ok_and(|now| now == b) { Ok(()) } else { Err("The keys did not arrive in the game's folder.".into()) }
    }
    fn save(&self, name: &str) -> Result<String, String> {
        let (b, p) = (Store::read(&self.game)?, self.profile(name)?);
        if !p.exists() && self.list(&self.own).len() >= MOST {
            return Err(format!("{MOST} is the most. Delete one first."));
        }
        std::fs::create_dir_all(&self.own).map_err(|e| e.to_string())?;
        Store::write(&p, &b)?;
        clean(name)
    }
    fn put(&self, b: &[u8]) -> Result<(), String> {
        let dir = self.own.join("backups");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if let Ok(old) = std::fs::read(&self.game) {
            let mut n = crate::watch::now_s();
            while dir.join(format!("{n}.sav")).exists() {
                n += 1;
            }
            Store::write(&dir.join(format!("{n}.sav")), &old)?;
            let all = self.list(&dir);
            for p in all.iter().take(all.len().saturating_sub(10)) {
                let _ = std::fs::remove_file(p);
            }
        }
        Store::write(&self.game, b)
    }
    fn apply(&self, name: &str, running: bool) -> Result<(), String> {
        if running {
            return Err("Close THE FINALS first. It would write its own keys over these.".into());
        }
        let b = Store::read(&self.profile(name)?).map_err(|_| "These saved keys could not be read.".to_string())?;
        self.put(&b)
    }
    fn undo(&self, running: bool) -> Result<(), String> {
        if running {
            return Err("Close THE FINALS first. It would write its own keys over these.".into());
        }
        let last = self.list(&self.own.join("backups")).pop().ok_or("Nothing to undo.")?;
        Store::write(&self.game, &Store::read(&last)?)?;
        std::fs::remove_file(last).map_err(|e| e.to_string())
    }
    fn state(&self) -> Value {
        let now = std::fs::read(&self.game).ok();
        let pairs = |b: &[u8]| -> Vec<Value> { changed(b).iter().map(|(a, k)| json!([nice(a), if k == "None" { "No key".into() } else { nice(k) }])).collect() };
        let saved: Vec<Value> = self
            .list(&self.own)
            .iter()
            .filter_map(|p| {
                let b = std::fs::read(p).ok()?;
                // the game may write the same keys in another way: what counts is the list
                let same = now.as_ref().is_some_and(|n| *n == b || !changed(&b).is_empty() && changed(n) == changed(&b));
                Some(json!({"name": p.file_stem()?.to_string_lossy(), "same": same, "keys": pairs(&b)}))
            })
            .collect();
        // what can be changed one by one: [the game's name, for people, its keys now (null: the game's standard)]
        let own = now.as_deref().and_then(keyfile::read);
        let single: Vec<Value> = own.iter().flat_map(|own| self.actions().into_iter().map(|a| {
            let k: Vec<Value> = own.iter().filter(|b| b.action == a && b.key != "None").map(|b| json!([b.key, nice(&b.key)])).collect();
            let set = own.iter().any(|b| b.action == a);
            json!([a, nice(&a), if set { json!(k) } else { Value::Null }])
        })).collect();
        json!({"single": single, "found": now.is_some(), "keys": now.as_deref().map(pairs).unwrap_or_default(), "saved": saved,
               "undo": !self.list(&self.own.join("backups")).is_empty()})
    }
}

pub fn state() -> Value {
    Store::here().map_or(Value::Null, |s| s.state())
}

/// While the game runs: notes the names of actions whose keys are changed in its menu
pub fn learn_now() {
    if let Ok(s) = Store::here() {
        s.actions();
    }
}

/// What the buttons on the page do. Gives the sentence for the page.
pub fn act(op: &str, v: &Value, running: bool) -> Result<String, String> {
    let (s, name) = (Store::here()?, v["name"].as_str().unwrap_or(""));
    match op {
        "keys_set" => s.set(v, running),
        "keys_save" => s.save(name).map(|n| format!("Saved as \"{n}\".")),
        "keys_use" => s.apply(name, running).map(|_| format!("\"{name}\" is in place for the next start of THE FINALS.")),
        "keys_undo" => s.undo(running).map(|_| "The keys from before are back.".into()),
        "keys_delete" => std::fs::remove_file(s.profile(name)?).map(|_| format!("\"{name}\" is deleted. The keys in the game stay.")).map_err(|e| e.to_string()),
        _ => Err(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sav(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut b = b"GVAS\x03\0\0\0".to_vec();
        let mut w = |s: &str| {
            b.extend((s.len() as i32 + 1).to_le_bytes());
            b.extend(s.as_bytes());
            b.push(0);
        };
        for (a, k) in pairs {
            for s in ["ActionName", "NameProperty", a, "Key", "StructProperty", "KeyName", "NameProperty", k] {
                w(s);
            }
        }
        b
    }

    #[test]
    fn reads_and_names_keys() {
        let b = sav(&[("IA_ToggleScoreboard", "CapsLock"), ("Dash", "LeftControl"), ("Dash", "LeftControl"), ("IA_UseGadget1", "None")]);
        assert_eq!(changed(&b).len(), 3);
        assert_eq!(nice("IA_ToggleScoreboard"), "Toggle Scoreboard");
        assert_eq!((nice("LeftControl"), nice("ThumbMouseButton2"), nice("Push_To_Talk"), nice("OpenURLNow")), ("Left Control".into(), "Thumb Mouse Button2".into(), "Push To Talk".into(), "Open URL Now".into()));
        assert!(changed(b"GVAS").is_empty() && changed(&[0xff; 64]).is_empty());
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(clean("  Heavy / Shield..\\ ").unwrap(), "Heavy  Shield");
        assert!(clean("../..").is_err() && clean("nul").is_err() && clean("COM1").is_err() && clean("").is_err());
        assert_eq!(clean("Größe").unwrap(), "Größe");
    }

    #[test]
    fn changes_single_keys() {
        let d = std::env::temp_dir().join(format!("fd-single-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("game")).unwrap();
        let s = Store { game: d.join("game").join(FILE), own: d.join("own") };
        let b = |a: &str, k: &str| Bind { action: a.into(), with: [false; 4], key: k.into() };
        let before = keyfile::tests::file(&[b("Dash", "Q"), b("Jump", "SpaceBar"), b("Jump", "MouseScrollDown")]);
        std::fs::write(&s.game, &before).unwrap();
        assert!(s.set(&json!({"action": "Dash", "keys": ["KeyE"]}), true).is_err(), "never while the game runs");
        assert!(s.set(&json!({"action": "Reload", "keys": ["KeyE"]}), false).is_err(), "never a name the game has not written");
        assert!(s.set(&json!({"action": "Dash", "keys": ["Escape"]}), false).is_err());
        assert_eq!(std::fs::read(&s.game).unwrap(), before);
        s.set(&json!({"action": "Dash", "keys": ["KeyE", "Mouse4"]}), false).unwrap();
        s.set(&json!({"action": "Jump", "keys": ["SpaceBar"]}), false).unwrap();
        s.set(&json!({"action": "Skill", "keys": []}), false).unwrap();
        let st = s.state();
        let one = |a: &str| st["single"].as_array().unwrap().iter().find(|x| x[0] == a).unwrap()[2].clone();
        assert_eq!((one("Dash"), one("Jump"), one("Skill"), one("InspectWeapon")), (json!([["E", "E"], ["ThumbMouseButton", "Thumb Mouse Button"]]), json!([["SpaceBar", "Space Bar"]]), json!([]), Value::Null));
        s.set(&json!({"action": "Dash", "keys": null}), false).unwrap();
        assert!(s.actions().contains(&"Dash".to_string()), "a name once seen stays known");
        for _ in 0..4 {
            s.undo(false).unwrap();
        }
        assert_eq!(std::fs::read(&s.game).unwrap(), before);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn saves_switches_and_undoes() {
        let d = std::env::temp_dir().join(format!("fd-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("game")).unwrap();
        let s = Store { game: d.join("game").join(FILE), own: d.join("own") };
        assert!(s.save("Light").is_err() && s.undo(false).is_err());
        let (light, heavy) = (sav(&[("Dash", "Q")]), sav(&[("Dash", "E")]));
        std::fs::write(&s.game, &light).unwrap();
        assert_eq!(s.save("Light").unwrap(), "Light");
        std::fs::write(&s.game, &heavy).unwrap();
        s.save("Heavy").unwrap();
        assert!(s.apply("Light", true).is_err(), "never while the game runs");
        assert_eq!(std::fs::read(&s.game).unwrap(), heavy);
        s.apply("Light", false).unwrap();
        assert_eq!(std::fs::read(&s.game).unwrap(), light);
        let st = s.state();
        assert_eq!((st["saved"][0]["name"].as_str(), st["saved"][0]["same"].as_bool(), st["saved"][1]["same"].as_bool()), (Some("Heavy"), Some(false), Some(true)));
        assert_eq!(st["keys"], json!([["Dash", "Q"]]));
        s.undo(false).unwrap();
        assert_eq!(std::fs::read(&s.game).unwrap(), heavy);
        // a damaged copy never reaches the game
        std::fs::write(s.profile("Light").unwrap(), b"junk").unwrap();
        assert!(s.apply("Light", false).is_err() && std::fs::read(&s.game).unwrap() == heavy);
        for i in 0..20 {
            let _ = s.save(&format!("p{i}"));
        }
        assert_eq!(s.list(&s.own).len(), MOST);
        for _ in 0..14 {
            s.apply("Heavy", false).unwrap();
        }
        assert_eq!(s.list(&s.own.join("backups")).len(), 10);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
