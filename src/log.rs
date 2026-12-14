//! A small log of what the app did (game seen, pop-ups shown, overlay or update problems), so a problem on a
//! player's PC can be found. %LOCALAPPDATA%\\FINALS DATA\\log.txt (Linux ~/.local/share/finals-data/log.txt), kept
//! under 200 KB: the older half is dropped when it grows past that. No names of other players, nothing private.

use std::io::Write;

pub fn log(msg: impl AsRef<str>) {
    let dir = crate::settings::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("log.txt");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 200_000) {
        if let Ok(t) = std::fs::read_to_string(&path) {
            let keep = &t[t.len() / 2..];
            let start = keep.find('\n').map(|i| i + 1).unwrap_or(0);
            let _ = std::fs::write(&path, &keep[start..]);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {}", crate::watch::now_s(), msg.as_ref());
    }
}
