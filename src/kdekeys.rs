//! The app's keys on KDE with Wayland. There a program that asks the old way (XGrabKey, through Xwayland) only gets its keys while an
//! old-style window is in front: in the game they worked, on the desktop and in every other window nothing happened. So the app asks
//! KDE itself (KGlobalAccel, the service behind System Settings, Shortcuts): KDE then says when the keys are pressed, wherever that is.
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::time::Duration;
use zbus::blocking::Connection;

const BUS: &str = "org.kde.kglobalaccel";
const APP: &str = "finals-data";

pub struct KdeKeys(Connection);

/// The four words KDE knows a key by: program, action, and both as people read them
fn id(action: &str, words: &str) -> Vec<String> {
    [APP, action, "FINALS-DATA", words].map(String::from).into()
}

impl KdeKeys {
    /// None: not KDE on Wayland, the old way works there. `pressed` gets the action's name.
    pub fn start(pressed: impl Fn(String) + Send + 'static) -> Option<KdeKeys> {
        std::env::var_os("WAYLAND_DISPLAY")?;
        let conn = zbus::blocking::connection::Builder::session().ok()?.method_timeout(Duration::from_secs(3)).build().ok()?;
        let there: bool = conn.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &BUS)
            .ok()?.body().deserialize().ok()?;
        if !there {
            return None;
        }
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(BUS).ok()?
            .interface("org.kde.kglobalaccel.Component").ok()?.member("globalShortcutPressed").ok()?.build();
        let signals = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, None).ok()?;
        std::thread::Builder::new().name("kde-keys".into()).spawn(move || {
            for m in signals.flatten() {
                if let Ok((program, action, _)) = m.body().deserialize::<(String, String, i64)>()
                    && program == APP
                {
                    pressed(action);
                }
            }
        }).ok()?;
        Some(KdeKeys(conn))
    }

    fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(&self, method: &str, body: &B) -> Option<zbus::Message> {
        self.0.call_method(Some(BUS), "/kglobalaccel", Some("org.kde.KGlobalAccel"), method, body)
            .map_err(|e| crate::log::log(format!("KDE keys, {method}: {e}"))).ok()
    }

    /// False: another program or KDE itself has these keys
    pub fn set(&self, action: &str, words: &str, key: i32) -> bool {
        let me = id(action, words);
        if self.call("doRegister", &me).is_none() {
            return false;
        }
        // 2: this program is here, 4: these keys count, not older ones KDE remembers
        let got = self.call("setShortcutKeys", &(&me, vec![(vec![key, 0, 0, 0],)], 6u32));
        got.and_then(|m| m.body().deserialize::<Vec<(Vec<i32>,)>>().ok()).is_some_and(|k| k.iter().any(|k| k.0.first() == Some(&key)))
    }

    /// The keys are free again for everybody
    pub fn drop_key(&self, action: &str) {
        self.call("unregister", &(APP, action));
    }
}

/// The number Qt has for these keys. None: a key that isn't in this list (then the old way is tried)
pub fn qt_key(k: &HotKey) -> Option<i32> {
    let name = k.key.to_string();
    let one = |s: &str| s.bytes().next().map(i32::from).filter(|_| s.len() == 1);
    let key = if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()).filter(|n| (1..=24).contains(n)) {
        0x0100_002f + n
    } else if let Some(c) = name.strip_prefix("Key").or(name.strip_prefix("Digit")).and_then(one) {
        c
    } else {
        match k.key {
            Code::Tab => 0x0100_0001,
            Code::Backspace => 0x0100_0003,
            Code::Enter => 0x0100_0004,
            Code::Insert => 0x0100_0006,
            Code::Delete => 0x0100_0007,
            Code::Pause => 0x0100_0008,
            Code::Home => 0x0100_0010,
            Code::End => 0x0100_0011,
            Code::ArrowLeft => 0x0100_0012,
            Code::ArrowUp => 0x0100_0013,
            Code::ArrowRight => 0x0100_0014,
            Code::ArrowDown => 0x0100_0015,
            Code::PageUp => 0x0100_0016,
            Code::PageDown => 0x0100_0017,
            Code::ScrollLock => 0x0100_0026,
            Code::Space => 0x20,
            _ => return None,
        }
    };
    let held = [(Modifiers::SHIFT, 0x0200_0000), (Modifiers::CONTROL, 0x0400_0000), (Modifiers::ALT, 0x0800_0000), (Modifiers::META, 0x1000_0000)];
    Some(held.iter().filter(|(m, _)| k.mods.contains(*m)).fold(key, |sum, (_, n)| sum | n))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_as_qt_numbers() {
        let n = |s: &str| qt_key(&s.parse::<HotKey>().unwrap());
        assert_eq!(n("Ctrl+Shift+F10"), Some(0x0600_0000 | 0x0100_0039));
        assert_eq!(n("Alt+K"), Some(0x0800_0000 | 'K' as i32));
        assert_eq!(n("Ctrl+1"), Some(0x0400_0000 | '1' as i32));
        assert_eq!((n("F1"), n("F12"), n("Insert")), (Some(0x0100_0030), Some(0x0100_003b), Some(0x0100_0006)));
        assert_eq!(n("Ctrl+NumpadAdd"), None);
    }
}
