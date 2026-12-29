//! Single keys in THE FINALS' key file. It is an Unreal save file whose list "OverrideBindings" has one entry for each key of every action
//! that was changed: the action, Shift, Ctrl, Alt, Cmd, the key ("None": no key). An action that is in the list uses only the keys
//! that stand there, one that is not uses the game's standard.
//!
//! Safe by design: the whole list is read and written again first. Only when that gives exactly the bytes the game wrote is it
//! understood, and only then can it be changed. After a game update with another format everything here just says no.

#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    pub action: String,
    /// Shift, Ctrl, Alt, Cmd
    pub with: [bool; 4],
    pub key: String,
}

const MARK: &str = "OverrideBindings";
const WITH: [&str; 4] = ["bShift", "bCtrl", "bAlt", "bCmd"];

fn text(b: &mut Vec<u8>, s: &str) {
    b.extend((s.len() as i32 + 1).to_le_bytes());
    b.extend(s.as_bytes());
    b.push(0);
}
fn number(b: &mut Vec<u8>, n: usize) {
    b.extend((n as i32).to_le_bytes());
}
fn name(b: &mut Vec<u8>, what: &str, value: &str) {
    text(b, what);
    text(b, "NameProperty");
    number(b, 0);
    number(b, value.len() + 5);
    b.push(0);
    text(b, value);
}
/// What stands before a struct: its name, its type, where the type is from
fn head(b: &mut Vec<u8>, kind: &str, from: &str) {
    number(b, 1);
    text(b, kind);
    number(b, 1);
    text(b, from);
    number(b, 0);
}
fn entry(b: &mut Vec<u8>, k: &Bind) {
    name(b, "ActionName", &k.action);
    for (n, on) in WITH.iter().zip(k.with) {
        text(b, n);
        text(b, "BoolProperty");
        number(b, 0);
        number(b, 0);
        b.push(if on { 0x10 } else { 0 });
    }
    text(b, "Key");
    text(b, "StructProperty");
    head(b, "Key", "/Script/InputCore");
    let mut inner = vec![];
    name(&mut inner, "KeyName", &k.key);
    text(&mut inner, "None");
    number(b, inner.len());
    b.push(0);
    b.extend(inner);
    text(b, "None");
}
/// The list with everything that belongs to it, as the game writes it
fn list(all: &[Bind]) -> Vec<u8> {
    let mut b = vec![];
    text(&mut b, MARK);
    text(&mut b, "ArrayProperty");
    number(&mut b, 1);
    text(&mut b, "StructProperty");
    head(&mut b, "InputActionKeyMapping", "/Script/Engine");
    let mut inner = vec![];
    number(&mut inner, all.len());
    for k in all {
        entry(&mut inner, k);
    }
    number(&mut b, inner.len());
    b.push(0);
    b.extend(inner);
    b
}

fn find(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| i + from)
}
fn read_text(data: &[u8], at: &mut usize) -> Option<String> {
    let n = i32::from_le_bytes(data.get(*at..*at + 4)?.try_into().ok()?);
    if !(2..=200).contains(&n) {
        return None;
    }
    let s = data.get(*at + 4..*at + 3 + n as usize)?;
    *at += 4 + n as usize;
    s.iter().all(|c| (32..127).contains(c)).then(|| String::from_utf8_lossy(s).into_owned())
}

/// Where the list is in the file, and what is in it. None: not a file this understands
fn parse(data: &[u8]) -> Option<(std::ops::Range<usize>, Vec<Bind>)> {
    let mut start = vec![];
    text(&mut start, MARK);
    let from = find(data, &start, 0)?;
    // count: right behind the head, whose length is always the same
    let first = from + list(&[]).len();
    let count = i32::from_le_bytes(data.get(first - 4..first)?.try_into().ok()?);
    if !(0..=2000).contains(&count) {
        return None;
    }
    let (mut at, mut all) = (first, vec![]);
    for _ in 0..count {
        let value = |at: &mut usize, what: &str| -> Option<String> {
            (read_text(data, at)? == what && read_text(data, at)? == "NameProperty").then_some(())?;
            *at += 9;
            read_text(data, at)
        };
        let action = value(&mut at, "ActionName")?;
        let mut with = [false; 4];
        for w in &mut with {
            read_text(data, &mut at)?;
            read_text(data, &mut at)?;
            *w = *data.get(at + 8)? != 0;
            at += 9;
        }
        let mut k = vec![];
        text(&mut k, "KeyName");
        at = find(data, &k, at).filter(|n| n - at < 100)?;
        let key = value(&mut at, "KeyName")?;
        at += 18; // twice "None"
        all.push(Bind { action, with, key });
    }
    // the proof: written again it is the same, byte for byte
    (data.get(from..at)? == list(&all)).then_some((from..at, all))
}

pub fn read(data: &[u8]) -> Option<Vec<Bind>> {
    Some(parse(data)?.1)
}

/// The file with other keys for one action. No keys: none at all. None: back to the game's standard (the action leaves the list)
pub fn set(data: &[u8], action: &str, keys: Option<&[Bind]>) -> Result<Vec<u8>, String> {
    let (place, mut all) = parse(data).ok_or("The game writes this file in a way this version does not know, so single keys can't be changed. Saved sets still work.")?;
    let at = all.iter().position(|b| b.action == action).unwrap_or(all.len());
    all.retain(|b| b.action != action);
    if let Some(keys) = keys {
        let none = [Bind { action: action.into(), with: [false; 4], key: "None".into() }];
        let new: Vec<Bind> = if keys.is_empty() { none.to_vec() } else { keys.iter().map(|k| Bind { action: action.into(), ..k.clone() }).collect() };
        all.splice(at.min(all.len())..at.min(all.len()), new);
    }
    let out = [&data[..place.start], &list(&all), &data[place.end..]].concat();
    if read(&out).as_ref() == Some(&all) { Ok(out) } else { Err("That did not work, nothing was changed.".into()) }
}

/// Unreal's name for a key the page saw ("KeyA", "Mouse4", "WheelUp"). None: the game can't use it
pub fn unreal(code: &str) -> Option<String> {
    let one = |c: &str| c.len() == 1;
    if let Some(l) = code.strip_prefix("Key").filter(|l| one(l) && l.as_bytes()[0].is_ascii_uppercase()) {
        return Some(l.into());
    }
    let digits = ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
    let digit = |p: &str| code.strip_prefix(p).filter(|d| one(d)).and_then(|d| digits.get(d.parse::<usize>().ok()?));
    if let Some(d) = digit("Digit") {
        return Some(d.to_string());
    }
    if let Some(d) = digit("Numpad") {
        return Some(format!("NumPad{d}"));
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=12).contains(n)) {
        return Some(format!("F{n}"));
    }
    const SAME: &[(&str, &str)] = &[
        ("Space", "SpaceBar"), ("ShiftLeft", "LeftShift"), ("ShiftRight", "RightShift"), ("ControlLeft", "LeftControl"), ("ControlRight", "RightControl"), ("AltLeft", "LeftAlt"), ("AltRight", "RightAlt"),
        ("Tab", "Tab"), ("CapsLock", "CapsLock"), ("Enter", "Enter"), ("Backspace", "BackSpace"), ("Insert", "Insert"), ("Delete", "Delete"), ("Home", "Home"), ("End", "End"), ("PageUp", "PageUp"), ("PageDown", "PageDown"),
        ("ArrowUp", "Up"), ("ArrowDown", "Down"), ("ArrowLeft", "Left"), ("ArrowRight", "Right"), ("NumpadMultiply", "Multiply"), ("NumpadAdd", "Add"), ("NumpadSubtract", "Subtract"), ("NumpadDecimal", "Decimal"), ("NumpadDivide", "Divide"),
        ("Mouse1", "LeftMouseButton"), ("Mouse2", "RightMouseButton"), ("Mouse3", "MiddleMouseButton"), ("Mouse4", "ThumbMouseButton"), ("Mouse5", "ThumbMouseButton2"), ("WheelUp", "MouseScrollUp"), ("WheelDown", "MouseScrollDown"),
    ];
    SAME.iter().find(|s| s.0 == code).map(|s| s.1.into())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    fn b(action: &str, key: &str) -> Bind {
        Bind { action: action.into(), with: [false; 4], key: key.into() }
    }
    /// A file as the game writes it, around this list
    pub fn file(all: &[Bind]) -> Vec<u8> {
        let mut f = b"GVAS\x03\0\0\0some versions".to_vec();
        text(&mut f, "/Script/Angelscript.EmbarkSaveGameClientKeyBindingsV2");
        f.push(0);
        f.extend(list(all));
        text(&mut f, "None");
        f.extend([0; 4]);
        f
    }
    #[test]
    fn one_key_changes_and_nothing_else() {
        let all = [b("Skill", "ThumbMouseButton2"), b("InspectWeapon", "None"), b("Jump", "SpaceBar"), b("Jump", "MouseScrollDown")];
        let f = file(&all);
        assert_eq!(read(&f).unwrap(), all);
        let n = set(&f, "Skill", Some(&[b("", "Q")])).unwrap();
        assert_eq!(read(&n).unwrap(), [b("Skill", "Q"), all[1].clone(), all[2].clone(), all[3].clone()]);
        assert_eq!(set(&n, "Skill", Some(&[b("", "ThumbMouseButton2")])).unwrap(), f, "and back is the same file");
        assert_eq!(read(&set(&f, "Jump", Some(&[])).unwrap()).unwrap()[2..], [b("Jump", "None")]);
        assert_eq!(read(&set(&f, "Jump", None).unwrap()).unwrap(), all[..2]);
        let shift = Bind { with: [true, false, true, false], ..b("Reload", "R") };
        assert_eq!(read(&set(&f, "Reload", Some(std::slice::from_ref(&shift))).unwrap()).unwrap()[4], shift);
    }
    #[test]
    fn a_format_it_does_not_know_stays_alone() {
        let f = file(&[b("Skill", "Q")]);
        for i in 0..f.len() {
            let mut x = f.clone();
            x[i] ^= 0x41;
            let _ = set(&x, "Skill", None); // never a crash
        }
        let at = find(&f, b"BoolProperty", 0).unwrap();
        let mut x = f.clone();
        x[at + 13] = 1;
        assert!(set(&x, "Skill", None).is_err() && read(b"GVAS").is_none() && read(&f[..f.len() - 40]).is_none());
    }
    #[test]
    fn keys_of_the_page() {
        for (a, k) in [("KeyQ", "Q"), ("Digit1", "One"), ("Numpad0", "NumPadZero"), ("F12", "F12"), ("Mouse5", "ThumbMouseButton2"), ("WheelDown", "MouseScrollDown"), ("ControlLeft", "LeftControl")] {
            assert_eq!(unreal(a).as_deref(), Some(k));
        }
        for a in ["Escape", "F13", "Key", "MetaLeft", "x", ""] {
            assert!(unreal(a).is_none(), "{a}");
        }
    }
    /// With the real file of a player: FD_KEYS=<file> cargo test real -- --ignored
    #[test]
    #[ignore]
    fn real_file() {
        let f = std::fs::read(std::env::var("FD_KEYS").unwrap()).unwrap();
        let all = read(&f).expect("understood");
        println!("{all:#?}");
        for k in &all {
            let own: Vec<Bind> = all.iter().filter(|b| b.action == k.action).cloned().collect();
            let other = set(&f, &k.action, Some(&[b("", "F7")])).unwrap();
            assert_ne!(other, f);
            if own.len() == 1 {
                assert_eq!(set(&other, &k.action, Some(&own)).unwrap(), f);
            }
        }
    }
}
