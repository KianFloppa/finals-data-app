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
//!
//! 1.2.0: the list comes first from the server status service (`/v1/ping/servers`, endpoints other players' apps found
//! answering in the last day first). With "Help the server status page" on, `report` sends the result there: per region
//! the ping, the lost tries and which endpoints answered. No name, no Embark ID; the service keeps only the country
//! Cloudflare sees, never the IP address (https://thefinals-data.pages.dev/privacy/).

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

const API: &str = "https://thefinals-data.eggers-kian.workers.dev";

fn load_list(site: &str) -> (List, &'static str) {
    for (url, from) in [(format!("{API}/v1/ping/servers"), "service"), (format!("{site}/data/ping-servers.json"), "site")] {
        if let Ok(text) = crate::net::get_text_within(&url, Duration::from_secs(8))
            && let Ok(l) = serde_json::from_str::<List>(&text)
            && !l.regions.is_empty()
        {
            return (l, from);
        }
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
                let mut alive: Vec<String> = Vec::new(); // endpoints that answered at least once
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
                    if !got.is_empty() {
                        alive.push(host.clone());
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
                let mut v = json!({"id": r.id, "name": r.name, "group": r.group, "host": host, "alive": alive,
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

/// Sends one result to the server status page (only called when the player turned the setting on). Returns whether the
/// service took it.
pub fn report(result: &Value) -> bool {
    let regions: Vec<Value> = result["regions"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| json!({"id": r["id"], "ms": r.get("ms").cloned().unwrap_or(Value::Null), "loss": r["loss"], "alive": r["alive"]}))
                .collect()
        })
        .unwrap_or_default();
    if regions.is_empty() {
        return false;
    }
    let body = json!({"v": env!("CARGO_PKG_VERSION"), "regions": regions}).to_string();
    let ok = crate::net::agent()
        .post(&format!("{API}/v1/ping/report"))
        .header("content-type", "application/json")
        .send(body.as_str())
        .map(|r| r.status().is_success())
        .unwrap_or(false);
    crate::log::log(format!("server status report: {}", if ok { "sent" } else { "not taken" }));
    ok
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
