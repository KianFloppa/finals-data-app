//! Experimental, off by default: the scoreboard reader. While THE FINALS is in front and Tab is held,
//! it takes ONE picture of the middle of the screen (at most every 10 seconds), reads the text in it
//! (Windows' own text recognition; tesseract on Linux) and looks the names up in the ranked board the
//! app already downloaded, so the lookup costs no network at all. It never reads or changes the game
//! itself, only the picture on the screen, like a screenshot tool.
//! Cost: one screen picture and about 0.1-0.3 s of text recognition per Tab press, on a background thread.

use crate::embark::{self, Board, Row};
use crate::settings::Settings;
use crate::watch::{RankedCache, league_slug};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Words on the scoreboard and in menus that are never names.
const NOT_NAMES: &[&str] = &[
    "team", "teams", "cash", "kills", "deaths", "assists", "revives", "score", "combat", "support", "objective", "ping",
    "name", "players", "player", "round", "rounds", "eliminated", "spectating", "contestants", "vault", "cashout",
    "cashouts", "total", "points", "time", "class", "light", "medium", "heavy", "ranked", "tournament", "world",
    "tour", "quick", "final", "finals", "the", "your", "you", "party", "squad", "lobby", "match", "mute", "report",
];

/// Lowercase and fold the letters text recognition mixes up (0/o, 1/l/i/|, 5/s), so "Junz1v" finds "Junziv".
pub fn norm(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            let c = c.to_ascii_lowercase();
            Some(match c {
                '0' => 'o',
                '1' | 'i' | '|' | '!' => 'l',
                '5' => 's',
                '8' => 'b',
                c if c.is_alphanumeric() || c == '.' || c == '_' || c == '-' => c,
                _ => return None,
            })
        })
        .collect()
}

fn strip_tags(line: &str) -> String {
    // "[CLUB] Name" -> "Name"
    let mut out = String::new();
    let mut depth = 0;
    for c in line.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = (depth - 1).max(0),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Finds ranked players among the text lines read from the screen. Pure, so it is unit tested.
pub fn match_lines(lines: &[String], rows: &[Row], me: &str) -> Vec<Value> {
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        let base = r.name.split('#').next().unwrap_or("");
        for n in [base, r.steam.as_str(), r.psn.as_str(), r.xbox.as_str()] {
            let k = norm(n);
            if k.chars().count() >= 3 {
                let v = index.entry(k).or_default();
                if !v.contains(&i) {
                    v.push(i);
                }
            }
        }
    }
    let mut cands: Vec<String> = vec![];
    for line in lines {
        let clean = strip_tags(line);
        cands.push(clean.clone());
        let words: Vec<&str> = clean.split_whitespace().collect();
        for (j, w) in words.iter().enumerate() {
            cands.push(w.to_string());
            if j + 1 < words.len() {
                cands.push(format!("{} {}", w, words[j + 1]));
            }
        }
    }
    let me_l = me.trim().to_lowercase();
    let mut seen: Vec<usize> = vec![];
    let mut out: Vec<(u32, Value)> = vec![];
    for c in cands {
        let k = norm(&c);
        if k.chars().count() < 4 || NOT_NAMES.contains(&k.as_str()) || k.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Some(ids) = index.get(&k) else { continue };
        let best = *ids.iter().min_by_key(|&&i| rows[i].rank).unwrap();
        if seen.contains(&best) {
            continue;
        }
        seen.push(best);
        let r = &rows[best];
        let is_me = !me_l.is_empty()
            && (r.name.to_lowercase() == me_l || r.name.to_lowercase().starts_with(&format!("{me_l}#")));
        out.push((
            r.rank,
            json!({"name": r.name, "rank": r.rank, "league": league_slug(r.league), "leagueName": embark::league_name(r.league),
                   "score": r.score, "club": r.club, "me": is_me, "more": ids.len() - 1}),
        ));
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, v)| v).take(12).collect()
}

pub enum ScanOut {
    Panel(Value),
    Note(String),
}

pub fn run(settings: Arc<Mutex<Settings>>, cache: RankedCache, out: Box<dyn Fn(ScanOut) + Send>) {
    let mut held = Duration::ZERO;
    let mut last: Option<Instant> = None;
    let mut pid: Option<u32> = None;
    let mut pid_checked: Option<Instant> = None;
    let mut own: Option<(Instant, Arc<Board>)> = None;
    loop {
        let (on, me) = {
            let s = settings.lock().unwrap();
            (s.scanner && !s.paused, s.player.clone())
        };
        if !on {
            held = Duration::ZERO;
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        if pid_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            pid_checked = Some(Instant::now());
            pid = crate::system::game_pid();
        }
        let Some(p) = pid else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let step = Duration::from_millis(100);
        if crate::system::tab_down() && crate::system::game_in_front(p) {
            held += step;
        } else {
            held = Duration::ZERO;
        }
        if held >= Duration::from_millis(300) && last.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            last = Some(Instant::now());
            // the ranked board: the one the rank watcher already has, or our own copy (refreshed every 30 min)
            let board = cache.lock().unwrap().clone().or_else(|| {
                if own.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1800)) {
                    let fetched = crate::net::get_text(embark::BASE.trim_end_matches('/')).and_then(|h| embark::parse(&h));
                    if let Ok(b) = fetched {
                        own = Some((Instant::now(), Arc::new(b)));
                    }
                }
                own.as_ref().map(|(_, b)| b.clone())
            });
            match (board, read_screen()) {
                (None, _) => out(ScanOut::Note("Could not load the ranked board".into())),
                (_, Err(e)) => out(ScanOut::Note(e)),
                (Some(b), Ok(lines)) => {
                    let players = match_lines(&lines, &b.rows, &me);
                    out(ScanOut::Panel(json!({"players": players, "read": lines.len()})));
                }
            }
        }
        std::thread::sleep(step);
    }
}

/// The part of the screen the scoreboard is in: the middle, without the outer edges.
fn crop(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let (x0, y0) = (w / 10, h / 20);
    (x0, y0, w - 2 * x0, h - 2 * y0)
}

#[cfg(windows)]
fn read_screen() -> Result<Vec<String>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (x0, y0, cw, ch) = crop(sw, sh);
        if cw <= 0 || ch <= 0 {
            return Err("No screen found".into());
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, cw, ch);
        let old = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, cw, ch, Some(screen), x0, y0, SRCCOPY | CAPTUREBLT).is_ok();
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: cw,
                biHeight: -ch,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (cw * ch * 4) as usize];
        let lines = GetDIBits(mem, bmp, 0, ch as u32, Some(px.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if !ok || lines == 0 {
            return Err("Could not take a picture of the screen".into());
        }
        if px.chunks_exact(4).step_by(97).all(|p| p[0] < 8 && p[1] < 8 && p[2] < 8) {
            return Err("The screen picture was black. Set THE FINALS to Windowed Fullscreen".into());
        }
        let (mut w, mut h) = (cw as usize, ch as usize);
        // Windows' text recognition takes pictures up to OcrEngine::MaxImageDimension (about 2,600 px)
        let max = OcrEngine::MaxImageDimension().unwrap_or(2600) as usize;
        while w > max || h > max {
            px = half(&px, w, h);
            w /= 2;
            h /= 2;
        }
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        let buf = CryptographicBuffer::CreateFromByteArray(&px).map_err(|e| e.to_string())?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w as i32, h as i32)
            .map_err(|e| e.to_string())?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|_| "Windows text recognition is not installed for your language".to_string())?;
        let result = engine.RecognizeAsync(&bitmap).map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?;
        let mut out = vec![];
        for line in result.Lines().map_err(|e| e.to_string())? {
            if let Ok(t) = line.Text() {
                out.push(t.to_string());
            }
        }
        Ok(out)
    }
}

/// Halves a BGRA picture (average of 2x2 pixels).
#[allow(dead_code)]
fn half(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (nw, nh) = (w / 2, h / 2);
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            for c in 0..4 {
                let s = |dx: usize, dy: usize| px[((y * 2 + dy) * w + x * 2 + dx) * 4 + c] as u32;
                out[(y * nw + x) * 4 + c] = ((s(0, 0) + s(1, 0) + s(0, 1) + s(1, 1)) / 4) as u8;
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn read_screen() -> Result<Vec<String>, String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};
    let (c, screen) = crate::system::x11_conn().ok_or("The scoreboard reader needs X11 or XWayland")?;
    let root = &c.setup().roots[*screen];
    let (x0, y0, cw, ch) = crop(root.width_in_pixels as i32, root.height_in_pixels as i32);
    let img = c
        .get_image(ImageFormat::Z_PIXMAP, root.root, x0 as i16, y0 as i16, cw as u16, ch as u16, !0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    if img.data.len() < (cw * ch * 4) as usize {
        return Err("Unexpected screen format".into());
    }
    // write a PPM picture (no image library needed) and let tesseract read it
    let mut ppm = format!("P6\n{cw} {ch}\n255\n").into_bytes();
    ppm.reserve((cw * ch * 3) as usize);
    for p in img.data.chunks_exact(4).take((cw * ch) as usize) {
        ppm.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let path = std::env::temp_dir().join(format!("finals-data-scan-{}.ppm", std::process::id()));
    std::fs::write(&path, ppm).map_err(|e| e.to_string())?;
    let res = std::process::Command::new("tesseract").arg(&path).arg("stdout").args(["--psm", "11"]).output();
    let _ = std::fs::remove_file(&path);
    let o = res.map_err(|_| "Install tesseract (tesseract-ocr) for the scoreboard reader on Linux".to_string())?;
    Ok(String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(rank: u32, name: &str, steam: &str, league: u32) -> Row {
        Row { rank, name: name.into(), steam: steam.into(), league: Some(league), score: 40000 - rank as i64, ..Default::default() }
    }

    #[test]
    fn finds_names_through_ocr_mistakes_and_tags() {
        let rows = vec![
            row(1, "perzzonTTV#5485", "perzzon", 21),
            row(168, "Junziv.TTV#4352", "Jun", 19),
            row(900, "Same#0001", "", 15),
            row(950, "Same#0002", "", 15),
            row(5000, "Team#1111", "", 10),
        ];
        let lines: Vec<String> = ["[FPS] Junz1v.TTV", "KILLS ASSISTS REVIVES", "perzzonTTV 12 3", "Same", "TEAM 2", "1234"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let found = match_lines(&lines, &rows, "Junziv.TTV#4352");
        let names: Vec<&str> = found.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["perzzonTTV#5485", "Junziv.TTV#4352", "Same#0001"]);
        assert_eq!(found[1]["me"], true);
        assert_eq!(found[2]["more"], 1);
        assert_eq!(found[0]["league"], "ruby");
    }

    #[test]
    fn halving_averages() {
        let px = vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(half(&px, 2, 2), vec![127, 127, 127, 255]);
    }
}
