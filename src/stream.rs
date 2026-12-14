//! Stream overlay for OBS: a tiny web server on this computer only (127.0.0.1:47392, never the network).
//!
//! - `/state.json`: what the overlay shows (rank, session numbers, the last rank change), from the rank watcher.
//! - `/overlay/...`, `/fonts/...`, `/img/leagues/...`: the overlay page itself. It is the FINALS DATA site's own
//!   overlay (site/overlay/w/), fetched from thefinals-data.pages.dev and kept in memory and on disk, so the app
//!   reuses the site's code and keeps working offline. On 127.0.0.1 the page reads /state.json instead of the API.
//!
//! Only GET, only those paths, small requests; everything else is 404.

use crate::settings::Settings;
use crate::watch::StreamShared;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47_392;
const ALLOWED: &[&str] = &["/overlay/", "/fonts/", "/img/leagues/"];

type Cache = Arc<Mutex<HashMap<String, (Instant, String, Vec<u8>)>>>;

pub fn start(state: StreamShared, settings: Arc<Mutex<Settings>>) {
    std::thread::Builder::new()
        .name("stream-overlay".into())
        .spawn(move || {
            let Ok(l) = TcpListener::bind(("127.0.0.1", PORT)) else { return };
            let cache: Cache = Arc::new(Mutex::new(HashMap::new()));
            for c in l.incoming().flatten() {
                if !settings.lock().unwrap().stream {
                    let _ = respond(&c, 503, "text/plain", b"The stream overlay is switched off in the FINALS DATA app.");
                    continue;
                }
                let (st, ca, se) = (state.clone(), cache.clone(), settings.clone());
                std::thread::spawn(move || handle(c, st, ca, se));
            }
        })
        .ok();
}

fn respond(mut c: &TcpStream, code: u16, mime: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Error",
    };
    write!(
        c,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    c.write_all(body)
}

fn handle(c: TcpStream, state: StreamShared, cache: Cache, settings: Arc<Mutex<Settings>>) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let mut first = String::new();
    let mut r = BufReader::new(&c);
    if r.read_line(&mut first).is_err() || first.len() > 2048 {
        return;
    }
    // drain the headers (bounded)
    let mut n = 0;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" || n > 64 {
            break;
        }
        n += 1;
    }
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    if method != "GET" {
        let _ = respond(&c, 405, "text/plain", b"GET only");
        return;
    }
    let path = target.split('?').next().unwrap_or("/");
    if path == "/state.json" {
        let body = state.lock().unwrap().to_string();
        let _ = respond(&c, 200, "application/json; charset=utf-8", body.as_bytes());
        return;
    }
    // the rank-change banner can play the same sounds as the pop-ups (built-in ones only)
    if path == "/sounds/up.ogg" || path == "/sounds/down.ogg" {
        let s = settings.lock().unwrap().clone();
        let name = if path.contains("down") { s.sound_down } else { s.sound_up };
        match crate::overlay::sound_bytes(&name) {
            Some(b) => {
                let _ = respond(&c, 200, "audio/ogg", b);
            }
            None => {
                let _ = respond(&c, 404, "text/plain", b"no sound");
            }
        }
        return;
    }
    if path == "/" || path == "/overlay" {
        let _ = respond(&c, 200, "text/html; charset=utf-8", b"<meta http-equiv=\"refresh\" content=\"0; url=/overlay/w/?w=card\">");
        return;
    }
    if path.contains("..") || !ALLOWED.iter().any(|a| path.starts_with(a)) {
        let _ = respond(&c, 404, "text/plain", b"not found");
        return;
    }
    match fetch_site(path, &cache) {
        Some((mime, body)) => {
            let _ = respond(&c, 200, &mime, &body);
        }
        None => {
            let _ = respond(&c, 404, "text/plain", b"not available offline yet");
        }
    }
}

/// The site's file: from memory (10 min), else from the site, else from the disk copy of the last good fetch.
fn fetch_site(path: &str, cache: &Cache) -> Option<(String, Vec<u8>)> {
    if let Some((t, m, b)) = cache.lock().unwrap().get(path) {
        if t.elapsed() < Duration::from_secs(600) {
            return Some((m.clone(), b.clone()));
        }
    }
    let disk = crate::settings::data_dir().join("overlay-cache").join(path.trim_start_matches('/').replace('/', "_") + ".bin");
    let url = format!("{}{}", crate::site(), path);
    let got = crate::net::agent().get(&url).call().ok().and_then(|mut resp| {
        if !(200..300).contains(&resp.status().as_u16()) {
            return None;
        }
        let mime = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
        let body = resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_vec().ok()?;
        Some((mime, body))
    });
    match got {
        Some((mime, body)) => {
            if let Some(d) = disk.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let mut file = mime.clone().into_bytes();
            file.push(b'\n');
            file.extend_from_slice(&body);
            let _ = std::fs::write(&disk, file);
            cache.lock().unwrap().insert(path.to_string(), (Instant::now(), mime.clone(), body.clone()));
            Some((mime, body))
        }
        None => {
            let file = std::fs::read(&disk).ok()?;
            let i = file.iter().position(|&b| b == b'\n')?;
            Some((String::from_utf8_lossy(&file[..i]).to_string(), file[i + 1..].to_vec()))
        }
    }
}
