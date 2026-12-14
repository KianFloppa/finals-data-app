//! Stream overlay for OBS: a tiny web server on this computer only (127.0.0.1:47392, never the network).
//!
//! - `/state.json`: what the overlay shows (rank, session numbers, the last rank change), from the rank watcher.
//! - `/overlay/...`, `/fonts/...`, `/img/leagues/...`: the overlay page itself; `/data/board-stats.json`: every
//!   board's cut-offs for the goal bar (1.0.18). It is the FINALS DATA site's own
//!   overlay (site/overlay/w/), fetched from thefinals-data.pages.dev and kept in memory and on disk, so the app
//!   reuses the site's code and keeps working offline. On 127.0.0.1 the page reads /state.json instead of the API.
//!
//! - `/popups`: the in-game pop-ups for OBS (1.0.8). The same page as the pop-up window over the game, plus a small
//!   bridge: the app pushes every pop-up through `/events` (server-sent events) the moment it shows it on screen,
//!   so Game Capture streams see exactly what the player sees, at the same time, in the same corner and size.
//! - `/events`: that push channel. Also sends "state" when the rank data changes, so the site's widgets update at once.
//!   The pop-up page connects with its size (`/events?w=1920&h=1080`), so the Overlay page can check the OBS setup.
//!
//! Only GET, only those paths, small requests, only for Host 127.0.0.1 / localhost (no DNS rebinding); everything
//! else is 404.

use crate::settings::Settings;
use crate::watch::StreamShared;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47_392;
const ALLOWED: &[&str] = &["/overlay/", "/fonts/", "/img/leagues/", "/data/board-stats.json"];

type Cache = Arc<Mutex<HashMap<String, (Instant, String, Vec<u8>)>>>;

/// At most this many OBS sources listening at once (each holds one small thread).
const MAX_CLIENTS: usize = 8;

/// The push channel: the newest events (numbered), how many sources listen, and the last rank data sent.
struct Hub {
    seq: u64,
    /// the newest events with their number and time; kept even while no source listens, so a source that reconnects
    /// (Last-Event-ID) gets what it missed in the last 15 s, like a "hide the panel" (1.0.21)
    events: VecDeque<(u64, Instant, String)>,
    clients: usize,
    last_state: String,
    /// The pop-up sources in OBS and their size (width, height), so the Overlay page can check the setup.
    sources: Vec<(u64, u32, u32)>,
    next_id: u64,
}

fn hub() -> &'static (Mutex<Hub>, Condvar) {
    static HUB: OnceLock<(Mutex<Hub>, Condvar)> = OnceLock::new();
    HUB.get_or_init(|| (Mutex::new(Hub { seq: 0, events: VecDeque::new(), clients: 0, last_state: String::new(), sources: vec![], next_id: 0 }), Condvar::new()))
}

/// Sends one event to every listening OBS source right now. A source that connects new only gets what happens after
/// that; one that reconnects gets what it missed in the last 15 s (its browser sends the last event number it saw).
pub fn mirror(event: &str, data: &Value) {
    let (m, cv) = hub();
    let mut h = m.lock().unwrap();
    h.seq += 1;
    let id = h.seq;
    // serde_json never writes a raw line break, so one "data:" line is always enough
    h.events.push_back((id, Instant::now(), format!("id: {id}\nevent: {event}\ndata: {data}\n\n")));
    while h.events.len() > 32 || h.events.front().is_some_and(|e| e.1.elapsed() > Duration::from_secs(60)) {
        h.events.pop_front();
    }
    cv.notify_all();
}

/// The rank data changed (not just its time stamp): tell the widgets to read /state.json now.
pub fn state_changed(v: &Value) {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("time");
    }
    let key = v.to_string();
    {
        let mut h = hub().0.lock().unwrap();
        if h.last_state == key {
            return;
        }
        h.last_state = key;
    }
    mirror("state", &serde_json::json!({}));
}

/// Size of every connected pop-up source in OBS (the /popups page reports its size when it connects).
pub fn obs_sources() -> Vec<(u32, u32)> {
    hub().0.lock().unwrap().sources.iter().map(|&(_, w, h)| (w, h)).collect()
}

/// `w=800&h=600` from a query string (only sane numbers).
fn size_param(query: &str) -> Option<(u32, u32)> {
    let mut w = None;
    let mut h = None;
    for kv in query.split('&') {
        match kv.split_once('=') {
            Some(("w", v)) => w = v.parse::<u32>().ok(),
            Some(("h", v)) => h = v.parse::<u32>().ok(),
            _ => {}
        }
    }
    let (w, h) = (w?, h?);
    (w > 0 && h > 0 && w <= 16_384 && h <= 16_384).then_some((w, h))
}

/// The pop-up page for OBS: the overlay window's own page with a bridge that receives the pop-ups.
fn popups_page() -> &'static [u8] {
    static PAGE: OnceLock<Vec<u8>> = OnceLock::new();
    PAGE.get_or_init(|| {
        crate::overlay::html()
            .replacen("default-src 'none';", "default-src 'none'; connect-src 'self';", 1)
            .replacen("media-src data:", "media-src data: 'self'", 1)
            .replacen("<head><meta charset=\"utf-8\">", "<head><meta charset=\"utf-8\"><title>FINALS DATA pop-ups</title>", 1)
            .replacen("</body>", &format!("<script>{}</script></body>", include_str!("../assets/popups-bridge.js")), 1)
            .into_bytes()
    })
}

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
    // read the headers (bounded); only the Host header matters
    let mut n = 0;
    let mut host = String::new();
    let mut last_id: Option<u64> = None;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" || n > 64 || h.len() > 4096 {
            break;
        }
        if h.len() > 5 && h[..5].eq_ignore_ascii_case("host:") {
            host = h[5..].trim().to_ascii_lowercase();
        }
        if h.len() > 14 && h[..14].eq_ignore_ascii_case("last-event-id:") {
            last_id = h[14..].trim().parse().ok();
        }
        n += 1;
    }
    // a web page that points its own domain name at 127.0.0.1 (DNS rebinding) sends its own Host: refuse it
    let local_host = host.is_empty() || {
        let name = host.rsplit_once(':').map(|(a, p)| if p == PORT.to_string() { a } else { "" }).unwrap_or(&host);
        name == "127.0.0.1" || name == "localhost"
    };
    if !local_host {
        let _ = respond(&c, 404, "text/plain", b"not found");
        return;
    }
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    if method != "GET" {
        let _ = respond(&c, 405, "text/plain", b"GET only");
        return;
    }
    let path = target.split('?').next().unwrap_or("/");
    if path == "/events" {
        drop(r);
        let size = target.split_once('?').and_then(|(_, q)| size_param(q));
        events(c, settings, size, last_id);
        return;
    }
    if path == "/popups" || path == "/popups/" {
        let _ = respond(&c, 200, "text/html; charset=utf-8", popups_page());
        return;
    }
    if path == "/state.json" {
        let body = state.lock().unwrap().to_string();
        let _ = respond(&c, 200, "application/json; charset=utf-8", body.as_bytes());
        return;
    }
    // the rank-change banner can play the same sounds as the pop-ups (built-in ones only)
    if path == "/sounds/up.ogg" || path == "/sounds/down.ogg" {
        let s = settings.lock().unwrap().clone();
        let which = if path.contains("down") { "down" } else { "up" };
        let name = if which == "down" { s.sound_down } else { s.sound_up };
        if name == "custom" {
            // the player's own file (checked when it was saved): a data: URL with base64 audio
            if let Some((mime, bytes)) = crate::settings::custom_sound(which).and_then(|d| {
                use base64::Engine;
                let (mime, b64) = d.strip_prefix("data:")?.split_once(";base64,")?;
                Some((mime.to_string(), base64::engine::general_purpose::STANDARD.decode(b64).ok()?))
            }) {
                let _ = respond(&c, 200, &mime, &bytes);
                return;
            }
        }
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

/// Counts a listening source for as long as it is connected.
struct Client(u64);
impl Drop for Client {
    fn drop(&mut self) {
        let mut h = hub().0.lock().unwrap();
        h.clients -= 1;
        h.sources.retain(|s| s.0 != self.0);
    }
}

/// The source went away (OBS closed, reloaded or resized it): the other side ended the connection.
fn closed(c: &TcpStream) -> bool {
    let mut b = [0u8; 1];
    if c.set_nonblocking(true).is_err() {
        return true;
    }
    let r = c.peek(&mut b);
    let _ = c.set_nonblocking(false);
    match r {
        Ok(0) => true,
        Ok(_) => false, // it sent something (it never does): still there
        Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
    }
}

/// Server-sent events: keeps the connection open and writes each new event the moment it happens. Every 3 s it checks
/// whether the source went away (and writes a comment line), which ends the thread.
fn events(mut c: TcpStream, settings: Arc<Mutex<Settings>>, size: Option<(u32, u32)>, last_id: Option<u64>) {
    let (m, cv) = hub();
    let (mut seen, id) = {
        let mut h = m.lock().unwrap();
        if h.clients >= MAX_CLIENTS {
            drop(h);
            let _ = respond(&c, 503, "text/plain", b"too many overlay sources");
            return;
        }
        h.clients += 1;
        h.next_id += 1;
        let id = h.next_id;
        if let Some((w, hh)) = size {
            h.sources.push((id, w, hh));
        }
        // a reconnect: replay what came after the last event it saw, if that was in the last 15 s
        let from = match last_id {
            Some(l) if l <= h.seq => h
                .events
                .iter()
                .filter(|e| e.0 > l && e.1.elapsed() < Duration::from_secs(15))
                .map(|e| e.0 - 1)
                .next()
                .unwrap_or(h.seq),
            _ => h.seq,
        };
        (from, id)
    };
    let _guard = Client(id);
    let _ = c.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = c.set_nodelay(true);
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: keep-alive\r\n\r\nretry: 1500\n\n";
    if c.write_all(head.as_bytes()).is_err() {
        return;
    }
    loop {
        let out: String = {
            let h = m.lock().unwrap();
            let (h, _) = cv.wait_timeout_while(h, Duration::from_secs(3), |h| h.seq == seen).unwrap();
            let new: String = h.events.iter().filter(|e| e.0 > seen).map(|e| e.2.as_str()).collect();
            seen = h.seq;
            new
        };
        if !settings.lock().unwrap().stream || closed(&c) {
            return;
        }
        let msg = if out.is_empty() { ": still here\n\n" } else { out.as_str() };
        if c.write_all(msg.as_bytes()).and_then(|_| c.flush()).is_err() {
            return;
        }
    }
}

/// The site's file: from memory (10 min), else from the site, else from the disk copy of the last good fetch.
fn fetch_site(path: &str, cache: &Cache) -> Option<(String, Vec<u8>)> {
    if let Some((t, m, b)) = cache.lock().unwrap().get(path)
        && t.elapsed() < Duration::from_secs(600) {
            return Some((m.clone(), b.clone()));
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

#[cfg(test)]
mod tests {
    use super::size_param;

    #[test]
    fn obs_size_from_the_query() {
        assert_eq!(size_param("w=2560&h=1440"), Some((2560, 1440)));
        assert_eq!(size_param("h=600&w=800&x=1"), Some((800, 600)));
        assert_eq!(size_param("w=0&h=600"), None);
        assert_eq!(size_param("w=abc&h=600"), None);
        assert_eq!(size_param("w=99999&h=600"), None);
        assert_eq!(size_param(""), None);
    }
}
