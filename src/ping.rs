//! Ping to THE FINALS' server regions (1.1.0, 2026-12-16).
//!
//! The game measures each region with a tiny UDP "QLKN" packet to port 7600 on its region endpoints, and those
//! endpoints answer with a 33-byte reply. The app sends the same small packet from this computer, so the numbers are
//! the player's own ping to each region. It never touches the game: no packets to the game's match connection, only
//! these ping endpoints, and only when the player presses "Test my ping".
//!
//! Probe format and the first endpoint list: FinalsPing (MIT, Copyright (c) 2026 FinalsPing contributors,
//! https://github.com/thba7/FinalsPing). Regions: Google Cloud's published IP ranges. The list comes from the site
//! (`/data/ping-servers.json`) so it can change without an app update; the copy built into the app is the fallback.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const BUILT_IN: &str = include_str!("../assets/ping-servers.json");
const REQ: [u8; 8] = *b"QLKN\x00\x00\x00\x09";
const RESP: [u8; 8] = *b"QLKN\x00\x01\x00\x19";
const ROUNDS: usize = 4; // probes per endpoint
const HOSTS_PER_REGION: usize = 3;
const TIMEOUT: Duration = Duration::from_millis(1000);

#[derive(Deserialize, Clone)]
struct Region {
    id: String,
    name: String,
    group: String,
    hosts: Vec<String>,
}

#[derive(Deserialize)]
struct List {
    #[serde(default = "default_port")]
    port: u16,
    regions: Vec<Region>,
}
fn default_port() -> u16 {
    7600
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let mut h = RandomState::new().build_hasher();
    h.write_u128(Instant::now().elapsed().as_nanos());
    let mut x = h.finish();
    for b in out.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
    out
}

/// One probe: round trip in milliseconds, or None if no valid answer came in time.
fn probe(addr: SocketAddr) -> Option<f64> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    let token: [u8; 4] = random_bytes();
    let mut pkt = Vec::with_capacity(17);
    pkt.extend_from_slice(&REQ);
    pkt.extend_from_slice(&token);
    pkt.extend_from_slice(&random_bytes::<5>());
    let start = Instant::now();
    sock.send_to(&pkt, addr).ok()?;
    let mut buf = [0u8; 256];
    while let Some(left) = TIMEOUT.checked_sub(start.elapsed()) {
        if left.is_zero() {
            break;
        }
        sock.set_read_timeout(Some(left)).ok()?;
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == addr && n == 33 && buf[..8] == RESP && buf[8..12] == token => {
                return Some(start.elapsed().as_secs_f64() * 1000.0);
            }
            Ok(_) => continue, // not our answer
            Err(_) => break,   // timed out
        }
    }
    None
}

fn load_list(site: &str) -> (List, &'static str) {
    let url = format!("{site}/data/ping-servers.json");
    if let Ok(text) = crate::net::get_text_within(&url, Duration::from_secs(8))
        && let Ok(l) = serde_json::from_str::<List>(&text)
        && !l.regions.is_empty()
    {
        return (l, "site");
    }
    (
        serde_json::from_str(BUILT_IN).expect("built-in ping list"),
        "built-in",
    )
}

/// Measure every region (a few seconds, all regions at the same time). Returns the result for the site's page.
pub fn run(site: &str) -> Value {
    let (list, from) = load_list(site);
    let port = list.port;
    let handles: Vec<_> = list
        .regions
        .into_iter()
        .map(|r| {
            std::thread::spawn(move || {
                let mut best: Option<(String, Vec<f64>, usize)> = None; // host, answers, probes sent
                for host in r.hosts.iter().take(HOSTS_PER_REGION) {
                    let Ok(ip) = host.parse::<std::net::IpAddr>() else { continue };
                    let addr = SocketAddr::new(ip, port);
                    let mut got = Vec::new();
                    for i in 0..ROUNDS {
                        if i > 0 {
                            std::thread::sleep(Duration::from_millis(120));
                        }
                        if let Some(ms) = probe(addr) {
                            got.push(ms);
                        }
                    }
                    let better = match &best {
                        None => true,
                        Some((_, b, _)) => median(&got).unwrap_or(f64::MAX) < median(b).unwrap_or(f64::MAX),
                    };
                    if better {
                        best = Some((host.clone(), got, ROUNDS));
                    }
                }
                let (host, got, sent) = best.unwrap_or_default();
                let mut v = json!({"id": r.id, "name": r.name, "group": r.group, "host": host,
                                   "loss": ((sent - got.len()) * 100).checked_div(sent).unwrap_or(100)});
                if let Some(m) = median(&got) {
                    let lo = got.iter().cloned().fold(f64::MAX, f64::min);
                    let hi = got.iter().cloned().fold(0.0, f64::max);
                    v["ms"] = json!(m.round() as i64);
                    v["min"] = json!(lo.round() as i64);
                    v["max"] = json!(hi.round() as i64);
                    v["jitter"] = json!((hi - lo).round() as i64);
                }
                v
            })
        })
        .collect();
    let regions: Vec<Value> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    let answered = regions.iter().filter(|r| r.get("ms").is_some()).count();
    crate::log::log(format!(
        "ping test: {answered} of {} regions answered (list: {from})",
        regions.len()
    ));
    json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
           "list": from, "regions": regions})
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = s.len();
    Some(if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    })
}

/// `FinalsData --ping-test`: print the measurement and exit (used by the cloud check, never needs a window).
pub fn cli(site: &str) {
    println!(
        "{}",
        serde_json::to_string_pretty(&run(site)).unwrap_or_default()
    );
}
