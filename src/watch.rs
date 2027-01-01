//! The rank watcher (one background thread). While THE FINALS runs it reads the player's boards
//! right after Embark refreshes them (about every 15 minutes), compares them with the last reading
//! and sends a pop-up when the rank or score changed. When the game closes it keeps going until the
//! last match has shown up on the boards, then sums up the session.
//! Traffic: about one board page (~0.5 MB) per board the player is on, per 15 minutes, only while playing.

use crate::embark::{self, Board, BoardInfo, Row};
use crate::settings::Settings;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub enum Cmd {
    Settings(Settings),
    CheckNow,
    ShowRank,
    /// The hotkey: show the rank right away from what is known (reads the boards first only if nothing is known yet).
    ShowRankNow,
    /// Start a new stream session: "this session" numbers count from now.
    ResetSession,
}

/// Everything the stream overlay shows, kept up to date by the watcher (read by stream.rs).
pub type StreamShared = Arc<Mutex<Value>>;

/// What the watcher tells the app.
pub enum Out {
    Toast(Value),
    Status(Value),
    /// The typed name matched exactly one player: their full Embark name ("Name#1234"), to save instead.
    Resolved(String),
}

/// The newest ranked board, shared with the scoreboard reader so it never downloads it twice.
pub type RankedCache = Arc<Mutex<Option<Arc<Board>>>>;

const REFRESH: u64 = 15 * 60; // Embark rebuilds its pages about this often (seconds); used when FINALS-DATA can't be reached
/// FINALS-DATA's own record of when Embark really updated each board (its Worker checks every board around the
/// expected update and compares every row). Embark's page time changes every few minutes, but the numbers about once
/// an hour, so the app asks this small list every 2 minutes and downloads a board from Embark only when it has new
/// numbers (plus one safety look every 30 minutes). Without an answer the old 15-minute rhythm is used.
const WORKER_BOARDS: &str = "https://thefinals-data.eggers-kian.workers.dev/v1/boards";
const WORKER_EVERY: Duration = Duration::from_secs(120);
const SAFETY_LOOK: Duration = Duration::from_secs(30 * 60);
const RECHECK_MISSING: Duration = Duration::from_secs(30 * 60);
const AFTER_EXIT: Duration = Duration::from_secs(25 * 60);

pub fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn num(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn signed(n: i64) -> String {
    if n > 0 { format!("+{}", num(n)) } else { num(n) }
}

pub fn league_slug(l: Option<u32>) -> String {
    let n = embark::league_name(l);
    if n.is_empty() || n == "Unranked" { String::new() } else { n.to_lowercase().replace(' ', "-") }
}

#[derive(Clone, Debug)]
struct Seen {
    rank: u32,
    score: i64,
    league: Option<u32>,
}

impl From<&Row> for Seen {
    fn from(r: &Row) -> Self {
        Seen { rank: r.rank, score: r.score, league: r.league }
    }
}

struct Tracked {
    info: BoardInfo,
    /// Steam, PlayStation, Xbox name and club of the player on this board (to show "is this you?").
    plat: [String; 4],
    unit: String,
    updated: u64,
    now: Option<Seen>,
    start: Option<Option<Seen>>,
    name: String,
    next: Instant,
    /// Board data arrived after the game closed (the last match is in).
    after_exit: bool,
    /// Where this board stood when the stream session started (app start or "reset session").
    sess: Option<Seen>,
}

/// One rank change, worked out from two readings of the same board. Pure, so it is unit tested.
pub fn change_toast(
    s: &Settings, label: &str, unit: &str, ranked: bool, old: Option<(u32, i64, Option<u32>)>, new: Option<(u32, i64, Option<u32>)>,
) -> Option<Value> {
    let kicker = label.to_uppercase();
    match (old, new) {
        (None, Some((rank, score, league))) => s.notify_gain.then(|| {
            json!({"cls":"up","kicker":kicker,"big":format!("#{}", num(rank as i64)),"side":"new",
                   "lines":[format!("You made the top 10,000 of {label}"), format!("{} {unit}", num(score))],
                   "league": if ranked { league_slug(league) } else { String::new() },"sound":"up"})
        }),
        (Some((rank, _, _)), None) => s.notify_drop.then(|| {
            json!({"cls":"down","kicker":kicker,"big":"10,000+","side":"out",
                   "lines":[format!("You dropped out of the top 10,000 of {label}"), format!("You were #{}", num(rank as i64))],
                   "league":"","sound":"down"})
        }),
        (Some((r0, s0, l0)), Some((r1, s1, l1))) => {
            let places = r0 as i64 - r1 as i64; // positive = climbed
            let own = s1 != s0;
            let want = if own {
                if s1 > s0 || places > 0 { s.notify_gain } else { s.notify_drop }
            } else {
                s.notify_pushed && places.unsigned_abs() >= s.pushed_min as u64 && places != 0
            };
            if !want || (places == 0 && !own) {
                return None;
            }
            let up = if own { s1 > s0 || (s1 == s0 && places > 0) } else { places > 0 };
            let side = match places {
                0 => "same place".to_string(),
                p if p > 0 => format!("up {} {}", num(p), if p == 1 { "place" } else { "places" }),
                p => format!("down {} {}", num(-p), if p == -1 { "place" } else { "places" }),
            };
            let mut lines = vec![];
            if own {
                lines.push(format!("{} {unit}, now {}", signed(s1 - s0), num(s1)));
            } else {
                lines.push("Other players moved you".to_string());
            }
            if ranked && l0 != l1 && l1.is_some() {
                let promo = l1 > l0;
                lines.push(format!("{} {}", if promo { "Promoted to" } else { "Down to" }, embark::league_name(l1)));
            }
            Some(json!({"cls": if up {"up"} else {"down"},"kicker":kicker,"big":format!("#{}", num(r1 as i64)),"side":side,"from":r0,
                        "lines":lines,"league": if ranked { league_slug(l1) } else { String::new() },
                        "sound": if up {"up"} else {"down"}}))
        }
        (None, None) => None,
    }
}

pub struct Watcher {
    s: Settings,
    rx: Receiver<Cmd>,
    out: Box<dyn Fn(Out) + Send>,
    cache: RankedCache,
    boards: HashMap<String, Tracked>,
    order: Vec<String>,
    game: Option<u32>,
    game_checked: Option<Instant>,
    /// When the game closed (session summary pending).
    exited: Option<Instant>,
    discovered: Option<Instant>,
    error: String,
    last_fetch: u64,
    hello_pending: bool,
    /// all of the game's processes (the game and its launcher), and the match signals they give (1.0.10)
    game_pids: Vec<u32>,
    probe: crate::signals::Probe,
    show_pending: bool,
    /// Look the name up once (at start and when it changes), even with the game closed.
    lookup_pending: bool,
    looking: bool,
    resolved: Option<String>,
    /// The typed name (without #1234) belongs to several players: the settings page asks to pick one.
    ambiguous: bool,
    stream: StreamShared,
    change_id: u64,
    last_change: Value,
    ruby_cut: Option<i64>,
    /// per board: (when Embark's numbers last changed, when the next update is expected), both ms; from FINALS-DATA
    known: HashMap<String, (u64, Option<u64>)>,
    known_at: Option<Instant>,
    known_ok: bool,
    /// 1.3.0: server warnings and season reminders (crate::alerts)
    srv_at: Option<Instant>,
    srv_failing: HashSet<String>,
    season_at: Option<Instant>,
    reminded: Vec<String>,
}

impl Watcher {
    pub fn new(s: Settings, rx: Receiver<Cmd>, out: Box<dyn Fn(Out) + Send>, cache: RankedCache, stream: StreamShared) -> Self {
        let s_player_empty = { let e = s.player.trim().is_empty(); move || e };
        Watcher {
            s, rx, out, cache, boards: HashMap::new(), order: vec![], game: None, game_checked: None, exited: None,
            discovered: None, error: String::new(), last_fetch: 0, hello_pending: false, show_pending: false, game_pids: vec![], probe: Default::default(),
            lookup_pending: !s_player_empty(), looking: false, resolved: None, ambiguous: false,
            stream, change_id: 0, last_change: Value::Null, ruby_cut: None,
            known: HashMap::new(), known_at: None, known_ok: false,
            srv_at: None, srv_failing: HashSet::new(), season_at: None, reminded: crate::alerts::load_reminded(),
        }
    }

    pub fn run(mut self) {
        loop {
            match self.rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Cmd::Settings(s)) => {
                    // saving the full name we found ourselves is not a new player
                    let same = s.player.eq_ignore_ascii_case(&self.s.player)
                        || self.resolved.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&s.player));
                    self.s = s;
                    if !same {
                        self.reset();
                        self.lookup_pending = !self.s.player.is_empty();
                    }
                    self.status();
                }
                Ok(Cmd::CheckNow) => {
                    self.discovered = None;
                    for t in self.boards.values_mut() {
                        t.next = Instant::now();
                    }
                }
                Ok(Cmd::ShowRankNow) => {
                    if self.discovered.is_some() && !self.tracked().is_empty() {
                        self.rank_toast("show");
                    } else {
                        self.show_pending = true;
                    }
                }
                Ok(Cmd::ResetSession) => {
                    for t in self.boards.values_mut() {
                        t.sess = t.now.clone();
                    }
                    self.status();
                }
                Ok(Cmd::ShowRank) => {
                    // read the boards the player is on again first, so the numbers are the newest
                    self.show_pending = true;
                    for t in self.boards.values_mut().filter(|t| t.now.is_some()) {
                        t.next = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.tick();
        }
    }

    fn reset(&mut self) {
        self.boards.clear();
        self.order.clear();
        self.discovered = None;
        self.error.clear();
        self.last_fetch = 0;
        self.resolved = None;
        self.ambiguous = false;
    }

    fn active(&self) -> bool {
        !self.s.player.is_empty()
            && (!self.s.only_game
                || self.game.is_some()
                || self.exited.is_some_and(|t| t.elapsed() < AFTER_EXIT)
                || self.show_pending
                || self.lookup_pending)
    }

    fn tick(&mut self) {
        // the game check costs about a millisecond; every 10 seconds is plenty
        if self.game_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            self.game_checked = Some(Instant::now());
            self.game_pids = crate::system::game_pids();
            let pid = self.game_pids.first().copied();
            match (self.game, pid) {
                (None, Some(_)) => {
                    crate::log::log(format!("THE FINALS detected ({} game processes)", self.game_pids.len()));
                    self.exited = None;
                    self.hello_pending = self.s.hello;
                    if self.s.detect_toast && self.s.overlay && !self.s.paused {
                        let mut lines = vec![if self.s.player.is_empty() {
                            "Type your Embark name in the app to get rank pop-ups".to_string()
                        } else {
                            format!("Watching {} for rank changes", self.s.player)
                        }];
                        if self.s.scanner {
                            lines.push("Lobby ranks is on: hold Tab on the scoreboard".into());
                        }
                        if self.s.over {
                            lines.push(format!("{}: this app over the game", self.s.over_keys));
                        }
                        lines.extend(crate::game_settings::start_line());
                        (self.out)(Out::Toast(json!({"cls":"info","kicker":"FINALS-DATA","big":"","side":"THE FINALS detected",
                            "lines":lines,"league":"","sound":""})));
                    }
                    for t in self.boards.values_mut() {
                        t.start = Some(t.now.clone());
                        t.after_exit = false;
                        t.next = Instant::now();
                    }
                    self.discovered = None; // look again: new boards (a new mode) may have started
                    self.game = pid;
                    self.status();
                }
                (Some(_), None) => {
                    crate::log::log("THE FINALS closed");
                    self.game = None;
                    self.probe.reset();
                    self.exited = Some(Instant::now());
                    self.status();
                }
                _ => self.game = pid,
            }
        }
        if self.game.is_some() {
            self.probe.tick(&self.game_pids);
            self.alerts();
        }
        if !self.active() {
            if self.exited.is_some_and(|t| t.elapsed() >= AFTER_EXIT) {
                self.finish_session();
            }
            return;
        }
        if self.discovered.is_none_or(|t| t.elapsed() >= Duration::from_secs(3 * 3600)) {
            self.discover();
        }
        if self.known_at.is_none_or(|t| t.elapsed() >= WORKER_EVERY) {
            self.ask_worker();
        }
        let due: Vec<String> = self.order.iter().filter(|k| self.boards[*k].next <= Instant::now()).cloned().collect();
        for slug in due {
            self.read(&slug);
        }
        if self.hello_pending && self.discovered.is_some() {
            self.hello_pending = false;
            if self.s.hello {
                self.rank_toast("hello");
            }
        }
        if self.show_pending && self.discovered.is_some() {
            self.show_pending = false;
            self.rank_toast("show");
        }
        if let Some(t) = self.exited {
            let found: Vec<&Tracked> = self.boards.values().filter(|b| b.now.is_some()).collect();
            if t.elapsed() >= AFTER_EXIT || (!found.is_empty() && found.iter().all(|b| b.after_exit)) {
                self.finish_session();
            }
        }
    }

    /// Asks FINALS-DATA which boards Embark has updated; a board with newer numbers than ours is read right away.
    fn ask_worker(&mut self) {
        self.known_at = Some(Instant::now());
        let list = crate::net::get_text_within(WORKER_BOARDS, Duration::from_secs(8))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok());
        let Some(list) = list else {
            if self.known_ok {
                crate::log::log("FINALS-DATA update times not reachable: back to checking Embark every 15 minutes");
            }
            self.known_ok = false;
            return;
        };
        self.known_ok = true;
        for b in list {
            let (Some(slug), Some(at)) = (b["slug"].as_str(), b["data_at"].as_u64()) else { continue };
            self.known.insert(slug.to_string(), (at, b["next_expected"].as_u64()));
        }
        let now = Instant::now();
        for (slug, t) in self.boards.iter_mut() {
            if let Some((at, _)) = self.known.get(slug) {
                // FINALS-DATA saw a page from after ours with other numbers: Embark has an update for us
                if t.updated != 0 && *at > t.updated && t.next > now {
                    t.next = now;
                }
            }
        }
    }

    /// The soonest expected Embark update of the boards we watch (ms), for the settings page.
    fn next_expected(&self) -> Option<u64> {
        self.order.iter().filter_map(|k| self.known.get(k).and_then(|x| x.1)).min()
    }

    /// Reads the current ranked board, learns which boards are live, then reads each of this season's
    /// boards once to find the player on them.
    fn discover(&mut self) {
        crate::modes::refresh();
        self.discovered = Some(Instant::now());
        self.looking = true;
        self.status();
        let first = match self.fetch_current() {
            Ok(b) => b,
            Err(e) => {
                self.error = format!("Could not reach the leaderboards: {e}");
                self.discovered = Some(Instant::now() - Duration::from_secs(3 * 3600 - 120)); // try again in 2 min
                self.looking = false;
                self.status();
                return;
            }
        };
        let season = first.live.iter().filter(|b| b.kind == 1).map(|b| b.season).max().unwrap_or(first.info.season);
        let wanted: Vec<BoardInfo> =
            first.live.iter().filter(|b| b.season >= season || (b.kind != 1 && b.season == 0)).cloned().collect();
        self.order = wanted.iter().map(|b| b.slug.clone()).collect();
        self.boards.retain(|k, _| wanted.iter().any(|b| &b.slug == k));
        let first_slug = first.info.slug.clone();
        self.take(first);
        for b in wanted {
            if b.slug == first_slug {
                continue;
            }
            std::thread::sleep(Duration::from_millis(1500)); // gentle on Embark's site
            self.read(&b.slug);
        }
        self.looking = false;
        self.lookup_pending = false;
        self.status();
    }

    fn fetch_current(&self) -> Result<Board, String> {
        // the plain leaderboard address redirects to the current ranked season
        let html = crate::net::get_text(embark::BASE.trim_end_matches('/'))?;
        embark::parse(&html)
    }

    fn read(&mut self, slug: &str) {
        match embark::fetch(slug) {
            Ok(b) => self.take(b),
            Err(e) => {
                self.error = format!("{slug}: {e}");
                if let Some(t) = self.boards.get_mut(slug) {
                    t.next = Instant::now() + Duration::from_secs(120);
                }
                self.status();
            }
        }
    }

    fn take(&mut self, b: Board) {
        self.error.clear();
        self.last_fetch = now_s();
        let slug = b.info.slug.clone();
        if !self.order.contains(&slug) {
            self.order.push(slug.clone());
        }
        let row = embark::find(&b.rows, &self.s.player).cloned();
        if row.is_none() && embark::count_same_name(&b.rows, &self.s.player) > 1 {
            self.ambiguous = true;
        }
        if let Some(r) = &row
            && !r.name.is_empty() && !r.name.eq_ignore_ascii_case(&self.s.player) && self.resolved.as_deref() != Some(r.name.as_str()) {
                self.resolved = Some(r.name.clone());
                (self.out)(Out::Resolved(r.name.clone()));
            }
        // Embark runs several servers, each with its own copy of the page: an older copy than the one we have is
        // skipped (it would look like a rank going back and then forward again)
        if let Some(t) = self.boards.get_mut(&slug) {
            if t.updated != 0 && b.updated < t.updated {
                t.next = Instant::now() + Duration::from_secs(90);
                return;
            }
        }
        let age = now_s().saturating_sub(b.updated / 1000);
        let in_session = self.game.is_some();
        let exited = self.exited.is_some();
        let t = self.boards.entry(slug.clone()).or_insert_with(|| Tracked {
            info: b.info.clone(),
            unit: b.unit.clone(),
            updated: 0,
            now: None,
            start: None,
            name: String::new(),
            next: Instant::now(),
            after_exit: false,
            plat: Default::default(),
            sess: None,
        });
        let fresh = b.updated != t.updated;
        let old = t.now.clone();
        let new = row.as_ref().map(Seen::from);
        let first_reading = t.updated == 0;
        t.updated = b.updated;
        t.info = b.info.clone();
        t.unit = b.unit.clone();
        if let Some(r) = &row {
            t.name = r.name.clone();
            t.plat = [r.steam.clone(), r.psn.clone(), r.xbox.clone(), r.club.clone()];
        }
        // when to read again: with FINALS-DATA's update times, when it says Embark has new numbers (asked every
        // 2 minutes) or after 30 minutes at the latest; without them, just after Embark's next page rebuild
        t.next = if new.is_none() && old.is_none() {
            Instant::now() + RECHECK_MISSING
        } else if self.known_ok {
            Instant::now() + SAFETY_LOOK
        } else if age < REFRESH {
            Instant::now() + Duration::from_secs((REFRESH - age + 40).max(30))
        } else if age < REFRESH + 10 * 60 {
            Instant::now() + Duration::from_secs(90)
        } else {
            Instant::now() + Duration::from_secs(5 * 60)
        };
        if t.sess.is_none() {
            t.sess = new.clone();
        }
        if fresh && !first_reading {
            if exited {
                t.after_exit = true;
            }
            // the stream overlay shows every own change (and others' moves if the player wants those)
            let ss = Settings { notify_gain: true, notify_drop: true, ..self.s.clone() };
            if let Some(mut ev) = change_toast(
                &ss, &crate::modes::shown(&t.info), &t.unit, t.info.ranked(),
                old.as_ref().map(|x| (x.rank, x.score, x.league)), new.as_ref().map(|x| (x.rank, x.score, x.league)),
            ) {
                self.change_id += 1;
                ev["id"] = json!(self.change_id);
                ev["board"] = json!(t.info.label());
                ev["at"] = json!(now_s());
                self.last_change = ev;
            }
            let label = t.info.label();
            let (unit, ranked) = (t.unit.clone(), t.info.ranked());
            // after a second change in the same session, the pop-up also says where the whole session stands
            let sess_line = match (&t.start, &new, &old) {
                (Some(Some(a)), Some(b), Some(o)) if o.score != a.score || o.rank != a.rank => Some(format!(
                    "This session: {} {}, #{} to #{}",
                    signed(b.score - a.score),
                    unit,
                    num(a.rank as i64),
                    num(b.rank as i64)
                )),
                _ => None,
            };
            t.now = new.clone();
            let muted = self.s.muted.iter().any(|m| m.eq_ignore_ascii_case(&label));
            if !self.s.paused && self.s.overlay && !muted {
                let o = old.map(|x| (x.rank, x.score, x.league));
                let n = new.map(|x| (x.rank, x.score, x.league));
                if let Some(mut toast) = change_toast(&self.s, &crate::modes::shown(&t.info), &unit, ranked, o, n) {
                    if let (Some(l), Some(lines)) = (sess_line, toast["lines"].as_array_mut())
                        && lines.len() < 3 {
                            lines.push(json!(l));
                        }
                    (self.out)(Out::Toast(toast));
                }
            }
        } else {
            t.now = new;
        }
        if t.start.is_none() && in_session {
            t.start = Some(t.now.clone());
        }
        if b.info.ranked() {
            // Ruby is the top 500 of ranked: the score of rank 500 is the cut-off
            self.ruby_cut = b.rows.iter().find(|r| r.rank == 500).map(|r| r.score).or(self.ruby_cut);
            *self.cache.lock().unwrap() = Some(Arc::new(b));
        }
        self.status();
    }

    fn tracked(&self) -> Vec<&Tracked> {
        let mut v: Vec<&Tracked> = self.order.iter().filter_map(|k| self.boards.get(k)).filter(|t| t.now.is_some()).collect();
        v.sort_by_key(|t| (!t.info.ranked(), t.now.as_ref().map(|n| n.rank).unwrap_or(u32::MAX)));
        v
    }

    /// 1.3.0: server warnings (every 5 minutes) and season end reminders (every 30 minutes), while the game runs.
    fn alerts(&mut self) {
        if !self.s.overlay || self.s.paused {
            return;
        }
        const API: &str = "https://thefinals-data.eggers-kian.workers.dev";
        if self.s.server_warn && !self.s.server_regions.is_empty() && self.srv_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(300)) {
            self.srv_at = Some(Instant::now());
            let get = |q: &str| {
                crate::net::get_text_within(&format!("{API}/v1/ping/status{q}"), Duration::from_secs(8))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            };
            if let (Some(mine), Some(all)) = (get("?country=me"), get("")) {
                let states = crate::alerts::region_states(&mine, &all);
                for t in crate::alerts::server_toasts(&states, &self.s.server_regions, &mut self.srv_failing) {
                    crate::log::log(format!("server warning: {} {}", t["kicker"], t["side"]));
                    (self.out)(Out::Toast(t));
                }
            }
        }
        if self.s.season_remind && self.discovered.is_some() && self.season_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1800)) {
            self.season_at = Some(Instant::now());
            let Some(seasons) = crate::net::get_text_within(&format!("{}/data/seasons.json", crate::site()), Duration::from_secs(8))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            else {
                return;
            };
            let standing = self
                .tracked()
                .into_iter()
                .find(|t| t.info.ranked())
                .and_then(|t| t.now.as_ref())
                .map(|n| (embark::league_name(n.league).to_string(), n.score, self.ruby_cut));
            if let Some((key, t)) = crate::alerts::season_toast(&seasons, now_s(), &self.reminded, standing) {
                crate::log::log(format!("season reminder {key}"));
                self.reminded.push(key);
                crate::alerts::save_reminded(&self.reminded);
                (self.out)(Out::Toast(t));
            }
        }
    }

    fn rank_toast(&mut self, why: &str) {
        // only modes that can be played today; if that leaves nothing, every board
        let all = self.tracked();
        let now: Vec<&Tracked> = all.iter().copied().filter(|t| crate::modes::playable(&t.info.slug)).collect();
        let list = if now.is_empty() { all } else { now };
        if list.is_empty() {
            let msg = if self.s.player.is_empty() {
                "Set your Embark name in the app first".to_string()
            } else {
                format!("{} is not in the top 10,000 of any board right now", self.s.player)
            };
            (self.out)(Out::Toast(json!({"cls":"info","kicker":"FINALS-DATA","big":"","side":"","lines":[msg],"league":"","sound":""})));
            return;
        }
        let main = list[0];
        let n = main.now.as_ref().unwrap();
        let mut lines = vec![if main.info.ranked() {
            format!("{}, {} RS", embark::league_name(n.league), num(n.score))
        } else {
            format!("{} {}", num(n.score), main.unit)
        }];
        for t in list.iter().skip(1).take(3) {
            let x = t.now.as_ref().unwrap();
            lines.push(format!("{} #{}", crate::modes::shown(&t.info), num(x.rank as i64)));
        }
        let kicker = if why == "hello" { format!("{} RIGHT NOW", crate::modes::shown(&main.info).to_uppercase()) } else { crate::modes::shown(&main.info).to_uppercase() };
        (self.out)(Out::Toast(json!({"cls":"info","kicker":kicker,"big":format!("#{}", num(n.rank as i64)),"side":main.name,
            "lines":lines,"league": if main.info.ranked() { league_slug(n.league) } else { String::new() },"sound":""})));
    }

    fn finish_session(&mut self) {
        self.exited = None;
        let mut lines = vec![];
        for t in self.order.iter().filter_map(|k| self.boards.get(k)) {
            let Some(start) = &t.start else { continue };
            match (start, &t.now) {
                (Some(a), Some(b)) if a.score != b.score || a.rank != b.rank => lines.push(format!(
                    "{}: {} {}, #{} to #{}",
                    crate::modes::shown(&t.info),
                    signed(b.score - a.score),
                    t.unit,
                    num(a.rank as i64),
                    num(b.rank as i64)
                )),
                (None, Some(b)) => lines.push(format!("{}: new in the top 10,000 at #{}", crate::modes::shown(&t.info), num(b.rank as i64))),
                (Some(_), None) => lines.push(format!("{}: out of the top 10,000", crate::modes::shown(&t.info))),
                _ => {}
            }
        }
        for t in self.boards.values_mut() {
            t.start = None;
        }
        if self.s.summary && self.s.overlay && !self.s.paused && !lines.is_empty() {
            lines.truncate(5);
            (self.out)(Out::Toast(json!({"cls":"info","kicker":"SESSION","big":"","side":"","lines":lines,"league":"","sound":"up"})));
        }
        self.status();
    }

    fn publish_stream(&self) {
        let boards: Vec<Value> = self
            .order
            .iter()
            .filter_map(|k| self.boards.get(k))
            .filter(|t| t.now.is_some())
            .map(|t| {
                let n = t.now.as_ref().unwrap();
                let st = t.sess.as_ref().unwrap_or(n);
                json!({"slug":t.info.slug,"label":t.info.label(),"ranked":t.info.ranked(),"unit":t.unit,"rank":n.rank,"score":n.score,
                       "league":embark::league_name(n.league),"leagueSlug":league_slug(n.league),"startRank":st.rank,"startScore":st.score,
                       "updated":t.updated/1000})
            })
            .collect();
        let v = json!({
            "player": self.boards.values().find(|t| !t.name.is_empty()).map(|t| t.name.clone()).unwrap_or(self.s.player.clone()),
            "game": self.game.is_some(),
            "boards": boards,
            "change": self.last_change,
            "rubyCut": self.ruby_cut,
            "time": now_s(),
        });
        crate::stream::state_changed(&v);
        *self.stream.lock().unwrap() = v;
    }

    fn status(&self) {
        self.publish_stream();
        let boards: Vec<Value> = self
            .order
            .iter()
            .filter_map(|k| self.boards.get(k))
            .filter(|t| t.now.is_some())
            .map(|t| {
                let n = t.now.as_ref().unwrap();
                json!({"slug":t.info.slug,"label":t.info.label(),"rank":n.rank,"score":n.score,"unit":t.unit,
                       "league":embark::league_name(n.league),"updated":t.updated/1000})
            })
            .collect();
        (self.out)(Out::Status(json!({
            "game": self.game.is_some(),
            "watching": self.active(),
            "looking": self.looking,
            "ambiguous": self.ambiguous && boards.is_empty(),
            "who": self.order.iter().filter_map(|k| self.boards.get(k)).find(|t| t.now.is_some() && !t.name.is_empty())
                .map(|t| json!({"name": t.name, "steam": t.plat[0], "psn": t.plat[1], "xbox": t.plat[2], "club": t.plat[3]})),
            "boards": boards,
            "checked": self.last_fetch,
            "nextUpdate": self.next_expected(),
            "error": self.error,
            "name": self.boards.values().find(|t| !t.name.is_empty()).map(|t| t.name.clone()).unwrap_or_default(),
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_get_commas() {
        assert_eq!(num(0), "0");
        assert_eq!(num(999), "999");
        assert_eq!(num(1000), "1,000");
        assert_eq!(num(1234567), "1,234,567");
        assert_eq!(num(-45000), "-45,000");
        assert_eq!(signed(312), "+312");
    }

    #[test]
    fn own_gain_pops_up_with_places_and_promotion() {
        let s = Settings::default();
        let t = change_toast(&s, "Ranked", "RS", true, Some((2140, 40908, Some(18))), Some((1980, 41220, Some(19)))).unwrap();
        assert_eq!(t["cls"], "up");
        assert_eq!(t["big"], "#1,980");
        assert_eq!(t["side"], "up 160 places");
        assert_eq!(t["lines"][0], "+312 RS, now 41,220");
        assert_eq!(t["lines"][1], "Promoted to Diamond 2");
        assert_eq!(t["league"], "diamond-2");
        assert_eq!(t["sound"], "up");
    }

    #[test]
    fn own_loss_and_settings() {
        let mut s = Settings::default();
        let t = change_toast(&s, "Ranked", "RS", true, Some((100, 50000, Some(20))), Some((130, 49800, Some(20)))).unwrap();
        assert_eq!(t["cls"], "down");
        assert_eq!(t["side"], "down 30 places");
        s.notify_drop = false;
        assert!(change_toast(&s, "Ranked", "RS", true, Some((100, 50000, None)), Some((130, 49800, None))).is_none());
    }

    #[test]
    fn others_moving_you_is_off_by_default_then_needs_the_minimum() {
        let mut s = Settings::default();
        assert!(change_toast(&s, "PowerShift", "points", false, Some((168, 172341, None)), Some((175, 172341, None))).is_none());
        s.notify_pushed = true;
        s.pushed_min = 10;
        assert!(change_toast(&s, "PowerShift", "points", false, Some((168, 172341, None)), Some((175, 172341, None))).is_none());
        let t = change_toast(&s, "PowerShift", "points", false, Some((168, 172341, None)), Some((190, 172341, None))).unwrap();
        assert_eq!(t["lines"][0], "Other players moved you");
        assert_eq!(t["league"], "");
    }

    #[test]
    fn entering_and_leaving_the_board() {
        let s = Settings::default();
        let t = change_toast(&s, "Quick Cash", "points", false, None, Some((9876, 5000, None))).unwrap();
        assert_eq!(t["side"], "new");
        let t = change_toast(&s, "Quick Cash", "points", false, Some((9990, 10, None)), None).unwrap();
        assert_eq!(t["cls"], "down");
        assert!(change_toast(&s, "x", "points", false, None, None).is_none());
    }

    #[test]
    fn no_change_no_popup() {
        let s = Settings { notify_pushed: true, pushed_min: 1, ..Default::default() };
        assert!(change_toast(&s, "Ranked", "RS", true, Some((5, 100, Some(1))), Some((5, 100, Some(1)))).is_none());
    }
}
