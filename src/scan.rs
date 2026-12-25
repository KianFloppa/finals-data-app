//! Experimental, off by default: the scoreboard reader. While THE FINALS is in front and Tab is held on the match
//! scoreboard (1.0.11: only when the picture shows a real scoreboard, never in the menus),
//! it takes ONE picture of the middle of the screen (a new one at most every 4 seconds), reads the text in it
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

/// OCR mixes digits up with letters in the #1234 part: read them back as digits.
fn digits(s: &str) -> Option<String> {
    let d: String = s
        .chars()
        .map(|c| match c {
            'o' | 'O' | 'D' | 'Q' => '0',
            'l' | 'I' | 'i' | '|' | '!' => '1',
            'S' | 's' => '5',
            'B' => '8',
            'Z' | 'z' => '2',
            c => c,
        })
        .collect();
    (d.len() == 4 && d.chars().all(|c| c.is_ascii_digit())).then_some(d)
}

/// Puts the scoreboard's rows back together. Text recognition hands back pieces (often one per cell, and the greyed
/// "#1234" apart from the name); each piece comes with its place on the screen. Pieces at the same height are one
/// row, read left to right. Input: (x, y, width, height, text).
pub fn rows_from_words(words: &[(f32, f32, f32, f32, String)]) -> Vec<String> {
    let mut ws: Vec<&(f32, f32, f32, f32, String)> = words.iter().filter(|w| !w.4.trim().is_empty() && w.3 > 0.0).collect();
    ws.sort_by(|a, b| (a.1 + a.3 / 2.0).total_cmp(&(b.1 + b.3 / 2.0)));
    let mut rows: Vec<(f32, f32, Vec<&(f32, f32, f32, f32, String)>)> = vec![]; // (center, height, pieces)
    for w in ws {
        let c = w.1 + w.3 / 2.0;
        match rows.last_mut() {
            Some((rc, rh, pieces)) if (c - *rc).abs() <= 0.5 * rh.max(w.3) => {
                pieces.push(w);
                *rc = pieces.iter().map(|p| p.1 + p.3 / 2.0).sum::<f32>() / pieces.len() as f32;
                *rh = rh.max(w.3);
            }
            _ => rows.push((c, w.3, vec![w])),
        }
    }
    rows.into_iter()
        .map(|(_, _, mut pieces)| {
            pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
            pieces.iter().map(|p| p.4.trim()).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// Real digits in a word (the #1234 part must be mostly real digits, so a word like "BOSS" is never a number).
fn real_digits(s: &str) -> usize {
    s.chars().filter(|c| c.is_ascii_digit()).count()
}

/// What text recognition makes of the game's grey "#": German Windows reads it as "Ä", on the red team also as "$*"
/// or "i*" (seen on a real scoreboard, 2026-12-14).
fn is_hash(c: char) -> bool {
    matches!(c, '#' | 'Ä' | 'ä' | 'À' | 'Á' | 'Â' | 'Ã' | 'Å' | '$' | '*' | '£' | '&' | '%' | '§')
}

/// The digits after the "#": as many as were read (the red team's grey digits are often cut short), 1 to 4.
fn disc_after(rest: &str) -> Option<String> {
    let rest = rest.trim_start_matches(is_hash);
    let mut d = String::new();
    for c in rest.chars() {
        let x = match c {
            '0'..='9' => c,
            'o' | 'O' | 'D' | 'Q' => '0',
            'l' | 'I' | 'i' | '|' | '!' => '1',
            'S' | 's' => '5',
            'B' => '8',
            'Z' | 'z' => '2',
            _ => break,
        };
        d.push(x);
        if d.len() == 4 {
            break;
        }
    }
    (!d.is_empty()).then_some(d)
}

/// The Embark IDs ("NAME#1234") in the text read from the screen, as (folded name, number). The number has 4 digits,
/// or fewer when the reader cut it short. A name may come with more than one guess. Accepted forms: "NAME#1234" with
/// any of the characters the reader makes of the "#" (see is_hash), "NAME #1234", "NAME 1234" and "NAME1234".
/// Plain words, team names ("THE BIG SPLASH"), money ("$20,000") and stats never count.
pub fn embark_ids(lines: &[String]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    // `numbers_ok`: a real "#" (or the "Ä" German reads) stood between, so a name of only numbers ("44#1622") counts too
    let add = |names: Vec<String>, d: String, numbers_ok: bool, out: &mut Vec<(String, String)>| {
        for name in names {
            let n = norm(name.trim_end_matches(is_hash));
            if n.chars().count() >= 2 && (numbers_ok || n.chars().any(|c| c.is_alphabetic())) && !out.contains(&(n.clone(), d.clone())) {
                out.push((n, d.clone()));
            }
        }
    };
    for line in lines {
        let clean = strip_tags(line);
        let words: Vec<&str> = clean.split_whitespace().collect();
        let before = |j: usize| -> Vec<String> {
            let mut v = vec![];
            if j >= 1 {
                v.push(words[j - 1].to_string());
            }
            if j >= 2 {
                v.push(format!("{}{}", words[j - 2], words[j - 1]));
            }
            v
        };
        for (j, w) in words.iter().enumerate() {
            // "NAME#1234" / "NAMEÄ1234" / "NAME$*0": the first "#"-like character after at least 2 name letters
            let chars: Vec<(usize, char)> = w.char_indices().collect();
            if let Some(&(bi, hc)) = chars.iter().skip(2).find(|(_, c)| is_hash(*c)) {
                let name = &w[..bi];
                if let Some(d) = disc_after(&w[bi..]) {
                    let mut names = vec![name.to_string()];
                    // "NOTABLETREEi*2": a lower-case letter glued to the "#" in an upper-case name is part of the "#"
                    let mut it = name.chars();
                    if let Some(last) = it.next_back() {
                        if last.is_lowercase() && it.clone().filter(|c| c.is_alphabetic()).all(|c| c.is_uppercase() || c == 'l') {
                            names.push(it.as_str().to_string());
                        }
                    }
                    if j >= 1 {
                        names.push(format!("{}{}", words[j - 1], name));
                    }
                    add(names, d, matches!(hc, '#' | 'Ä' | 'ä'), &mut out);
                    continue;
                }
            }
            // "#1234" / "Ä1234" as its own piece after the name
            if w.chars().next().is_some_and(is_hash) && j >= 1 {
                if let Some(d) = disc_after(w) {
                    if w.chars().filter(|c| c.is_ascii_digit()).count() >= 1 {
                        add(before(j), d, w.starts_with(['#', 'Ä', 'ä']), &mut out);
                    }
                }
                continue;
            }
            // "1234" or "H1234" right after a name: the "#" was not read
            let core = w.strip_prefix(['H', '*']).unwrap_or(w);
            if core.chars().count() == 4 && real_digits(core) >= 3 && j >= 1 && words[j - 1].chars().any(|c| c.is_alphabetic()) {
                if let Some(d) = digits(core) {
                    add(before(j), d, false, &mut out);
                }
                continue;
            }
            // "NAME1234": glued, the last 4 are digits and letters come before them
            let cs: Vec<char> = w.chars().collect();
            if cs.len() >= 6 && cs[cs.len() - 4..].iter().all(|c| c.is_ascii_digit()) {
                let name: String = cs[..cs.len() - 4].iter().collect();
                if name.chars().filter(|c| c.is_alphabetic()).count() >= 2 {
                    let d: String = cs[cs.len() - 4..].iter().collect();
                    let mut names = vec![name.clone()];
                    if j >= 1 {
                        names.push(format!("{}{}", words[j - 1], name));
                    }
                    add(names, d, false, &mut out);
                }
            }
        }
    }
    out
}

/// Scoreboard rows with stats but no Embark ID: names the reader skipped (it happens with short names next to the
/// platform icons, like "NIX" or "44"). Pure, so it is unit tested.
pub fn rows_without_id(lines: &[String]) -> usize {
    lines
        .iter()
        .filter(|l| {
            let numbers = l
                .split_whitespace()
                .filter(|w| w.chars().any(|c| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_digit() || c == ','))
                .count();
            numbers >= 2 && embark_ids(std::slice::from_ref(*l)).is_empty()
        })
        .count()
}

/// Same name, or one misread letter in a name of 6 letters or more (same length: text recognition swaps letters,
/// it rarely drops one; "CHEEPIE" is not "CheepieX").
fn same_name(read: &str, real: &str) -> bool {
    read == real || (read.chars().count() == real.chars().count() && real.chars().count() >= 6 && edits(read, real) == 1)
}

fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// What one Tab press found.
pub struct Scan {
    pub players: Vec<Value>,
    /// Embark IDs read on the screen (ranked or not): a match scoreboard shows 8 to 12
    pub ids: usize,
    /// the player's own Embark ID was on the screen
    pub me_seen: bool,
}

impl Scan {
    /// Only a real match scoreboard counts: the player's own ID and 3 more, or 6 IDs. In the menus
    /// (lobby, career, leaderboards) nothing is shown.
    pub fn is_scoreboard(&self) -> bool {
        // a pop-up (one ID at most) or the menus never get there; a scoreboard shows 8 to 12
        (self.me_seen && self.ids >= 4) || self.ids >= 6
    }
}

/// Finds ranked players among the text lines read from the screen. Pure, so it is unit tested.
/// A player counts only when the whole Embark ID matches: the #1234 exactly, the name exactly after folding the
/// letters text recognition mixes up, or with one misread letter (see same_name).
pub fn match_lines(lines: &[String], rows: &[Row], me: &str) -> Scan {
    let ids = embark_ids(lines);
    let split = |full: &str| -> Option<(String, String)> {
        let (n, d) = full.rsplit_once('#')?;
        Some((norm(n), d.to_string()))
    };
    let me_id = split(me.trim());
    // a cut-short number (1 to 3 digits read) fits when the real number starts with it and the name is exact
    let fits = |n: &str, d: &str, rn: &str, rd: &str| -> bool {
        if d.len() == 4 { d == rd && same_name(n, rn) } else { rd.starts_with(d) && n == rn }
    };
    let me_seen = me_id.as_ref().is_some_and(|m| ids.iter().any(|(n, d)| fits(n, d, &m.0, &m.1)));
    let mut by_disc: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some((n, d)) = split(&r.name) {
            by_disc.entry(d).or_default().push(i);
            by_name.entry(n).or_default().push(i);
        }
    }
    let me_l = me.trim().to_lowercase();
    let mut seen: Vec<usize> = vec![];
    let mut out: Vec<(u32, Value)> = vec![];
    for (n, d) in &ids {
        let best = if d.len() == 4 {
            let Some(cands) = by_disc.get(d) else { continue };
            let hit = cands
                .iter()
                .filter_map(|&i| {
                    let (rn, _) = split(&rows[i].name)?;
                    same_name(n, &rn).then(|| (edits(n, &rn), i))
                })
                .min();
            let Some((_, best)) = hit else { continue };
            best
        } else {
            // only the start of the number was read: the exact name, and only if one ranked player fits
            let Some(cands) = by_name.get(n) else { continue };
            let fitting: Vec<usize> = cands.iter().copied().filter(|&i| split(&rows[i].name).is_some_and(|(_, rd)| rd.starts_with(d.as_str()))).collect();
            if fitting.len() != 1 {
                continue;
            }
            fitting[0]
        };
        if seen.contains(&best) {
            continue;
        }
        seen.push(best);
        let r = &rows[best];
        let is_me = !me_l.is_empty() && r.name.to_lowercase() == me_l;
        out.push((
            r.rank,
            json!({"name": r.name, "rank": r.rank, "league": league_slug(r.league), "leagueName": embark::league_name(r.league),
                   "score": r.score, "club": r.club, "me": is_me, "more": 0}),
        ));
    }
    out.sort_by_key(|(rank, _)| *rank);
    let mut discs: Vec<&String> = ids.iter().map(|(_, d)| d).collect();
    discs.sort();
    discs.dedup();
    Scan { players: out.into_iter().map(|(_, v)| v).take(12).collect(), ids: discs.len(), me_seen }
}

/// The scoreboard key from THE FINALS' own key bindings file (SaveGames\EmbarkSaveGameClientKeyBindings.sav). The
/// file only lists keys the player changed; nothing there means the default, Tab. Read like any file on the disk:
/// the game itself is never touched.
pub fn scoreboard_binding(data: &[u8]) -> Option<String> {
    // the file is a list of length-prefixed names: ... ActionName, NameProperty, <action> ... KeyName, NameProperty, <key>
    let mut words: Vec<String> = vec![];
    let mut i = 0;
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
    let mut action: Option<&str> = None;
    for (k, w) in words.iter().enumerate() {
        if w == "ActionName" {
            action = words.get(k + 2).map(|s| s.as_str());
        }
        if w == "KeyName" && action.is_some_and(|a| a.to_ascii_lowercase().contains("scoreboard")) {
            if let Some(key) = words.get(k + 2).filter(|k| *k != "None") {
                return Some(key.clone());
            }
        }
    }
    None
}

/// Unreal's key names to Windows virtual key codes (keyboard and mouse buttons).
pub fn ue_key_to_vk(name: &str) -> Option<u16> {
    let n = name.trim();
    let single = n.len() == 1 && n.as_bytes()[0].is_ascii_alphabetic();
    if single {
        return Some(n.as_bytes()[0].to_ascii_uppercase() as u16);
    }
    let digits = ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
    if let Some(i) = digits.iter().position(|d| d.eq_ignore_ascii_case(n)) {
        return Some(0x30 + i as u16);
    }
    if let Some(f) = n.strip_prefix('F').and_then(|x| x.parse::<u16>().ok()).filter(|f| (1..=24).contains(f)) {
        return Some(0x6F + f);
    }
    Some(match n {
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "LeftShift" => 0xA0,
        "RightShift" => 0xA1,
        "LeftControl" => 0xA2,
        "RightControl" => 0xA3,
        "LeftAlt" => 0xA4,
        "RightAlt" => 0xA5,
        "Enter" => 0x0D,
        "SpaceBar" => 0x20,
        "BackSpace" => 0x08,
        "Tilde" => 0xC0,
        "Backslash" => 0xDC,
        "Slash" => 0xBF,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Semicolon" => 0xBA,
        "Apostrophe" => 0xDE,
        "LeftBracket" => 0xDB,
        "RightBracket" => 0xDD,
        "Hyphen" => 0xBD,
        "Equals" => 0xBB,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "RightMouseButton" => 0x02,
        "MiddleMouseButton" => 0x04,
        "ThumbMouseButton" => 0x05,
        "ThumbMouseButton2" => 0x06,
        _ => return None,
    })
}

/// The key that opens the scoreboard: from the game's own key bindings, read again every 30 s; Tab if nothing set.
struct KeyWatch {
    read: Option<Instant>,
    vk: u16,
    name: String,
}

impl KeyWatch {
    fn key(&mut self) -> u16 {
        if self.read.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            self.read = Some(Instant::now());
            let found = crate::signals::save_dir()
                .and_then(|d| std::fs::read(d.join("EmbarkSaveGameClientKeyBindings.sav")).ok())
                .and_then(|b| scoreboard_binding(&b))
                .and_then(|k| ue_key_to_vk(&k).map(|vk| (k, vk)));
            let (name, vk) = found.unwrap_or(("Tab".to_string(), 0x09));
            if name != self.name {
                crate::log::log(format!("lobby ranks: scoreboard key is {name}"));
                self.name = name;
                self.vk = vk;
            }
        }
        self.vk
    }
}

/// One leaderboard's players found in the lobby.
pub struct BoardHits {
    pub label: String,
    pub ranked: bool,
    pub unit: String,
    pub players: Vec<Value>,
}

fn fmt_n(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Which rank each lobby player shows: the chosen mode's; when they are not on its top 10,000 (and `best` is on),
/// their best other board (the lowest rank number). Players on Ranked always carry their league for the badge, and
/// a non-ranked line says their Ranked league and rank too. Pure, so it is unit tested.
pub fn lobby_panel(hits: &[BoardHits], chosen: &str, best: bool) -> Vec<Value> {
    let mut by: Vec<(String, Vec<(usize, &Value)>)> = vec![];
    for (bi, h) in hits.iter().enumerate() {
        for p in &h.players {
            let name = p["name"].as_str().unwrap_or("").to_string();
            match by.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                Some((_, v)) => v.push((bi, p)),
                None => by.push((name, vec![(bi, p)])),
            }
        }
    }
    let chosen = chosen.to_lowercase();
    let mut out: Vec<(u8, u64, Value)> = vec![];
    for (name, entries) in by {
        let rank_of = |p: &Value| p["rank"].as_u64().unwrap_or(u64::MAX);
        let (pick, is_best) = match entries.iter().find(|(bi, _)| hits[*bi].label.to_lowercase() == chosen) {
            Some(e) => (*e, false),
            None if best => (*entries.iter().min_by_key(|(_, p)| rank_of(p)).unwrap(), true),
            None => continue,
        };
        let (bi, p) = pick;
        let h = &hits[bi];
        let ranked = entries.iter().find(|(b, _)| hits[*b].ranked).map(|(_, p)| *p);
        let also = match (h.ranked, ranked) {
            (false, Some(r)) => format!("Ranked {} #{}", r["leagueName"].as_str().unwrap_or(""), fmt_n(rank_of(r))),
            _ => String::new(),
        };
        out.push((
            u8::from(is_best),
            rank_of(p),
            json!({"name": name, "club": p["club"], "me": p["me"], "rank": p["rank"], "score": p["score"], "unit": h.unit,
                   "board": h.label, "best": is_best, "league": ranked.map(|r| r["league"].clone()).unwrap_or(json!("")),
                   "leagueName": if h.ranked { p["leagueName"].clone() } else { json!("") }, "also": also, "more": 0}),
        ));
    }
    out.sort_by_key(|(b, r, _)| (*b, *r));
    out.into_iter().map(|(_, _, v)| v).take(12).collect()
}

/// Every mode's leaderboard of this season (Ranked comes from the rank watcher), kept for 20 minutes and read in the
/// background while the game runs and lobby ranks is on, so a Tab press never waits for the internet.
type Store = Arc<Mutex<HashMap<String, (Instant, Arc<Board>)>>>;

/// The mode boards worth showing in a lobby: this season's mode boards ("s12tdm", "s12bo" ...), without Ranked
/// (separate), Sponsor (not a mode) and event boards with their own names like "orf" (Örf, 2026-12), whose points
/// say nothing about the mode being played.
pub fn is_mode_board(b: &embark::BoardInfo, season: u32) -> bool {
    !b.ranked() && b.season == season && b.kind != 7 && !b.name.eq_ignore_ascii_case("Sponsor") && b.slug.starts_with(&format!("s{season}"))
}

fn mode_boards(ranked: &Board) -> Vec<embark::BoardInfo> {
    ranked.live.iter().filter(|b| is_mode_board(b, ranked.info.season)).cloned().collect()
}

/// Auto: the board most players on this scoreboard are on. Matchmaking puts players of one mode together, so that
/// is the mode being played (a real TDM lobby, 2026-12-14: 5 on Team Deathmatch, 4 on Blast Off, 1 on Ranked).
/// It counts as sure with at least 3 players on that board, or a lead of 2 over the next one. A thin lead (a TDM
/// lobby of 2026-12-14 read 2 on Blast Off, 1 on TDM and showed Blast Off) is not sure: then the mode of the
/// player's own last rank change wins if anyone here is on it, else the leader, marked as a guess. A tie goes to
/// the last rank change, then Ranked. Nobody anywhere: the last rank change, else Ranked. Pure, so it is unit tested.
/// Returns the board and whether it is sure.
pub fn auto_board(hits: &[BoardHits], last: Option<&str>) -> (String, bool) {
    let last = last.filter(|l| !l.is_empty());
    let mut counts: Vec<(usize, &BoardHits)> = hits.iter().map(|h| (h.players.len(), h)).collect();
    counts.sort_by(|a, b| b.0.cmp(&a.0));
    let most = counts.first().map(|c| c.0).unwrap_or(0);
    let next = counts.get(1).map(|c| c.0).unwrap_or(0);
    if most == 0 {
        return (last.unwrap_or("Ranked").to_string(), false);
    }
    let is_last = |h: &BoardHits| last.is_some_and(|l| h.label.eq_ignore_ascii_case(l));
    let tied: Vec<&BoardHits> = counts.iter().filter(|c| c.0 == most).map(|c| c.1).collect();
    let leader = tied.iter().find(|h| is_last(h)).or_else(|| tied.iter().find(|h| h.ranked)).unwrap_or(&tied[0]);
    let sure = tied.len() == 1 && (most >= 3 || most >= next + 2);
    if sure {
        return (leader.label.clone(), true);
    }
    // thin lead or tie: the player's own last mode, if anyone on this scoreboard is on that board
    if let Some(h) = hits.iter().find(|h| is_last(h) && !h.players.is_empty()) {
        return (h.label.clone(), tied.len() > 1 && is_last(leader));
    }
    (leader.label.clone(), false)
}

/// The mode's name, if it is written on the scoreboard. A line with an Embark ID is a player, whatever they are called.
fn mode_on_screen(lines: &[String]) -> Option<&'static str> {
    let text: Vec<String> = lines.iter().filter(|l| embark_ids(std::slice::from_ref(*l)).is_empty()).map(|l| l.to_uppercase()).collect();
    let has = |w: &str| text.iter().any(|l| l.contains(w));
    [("JINGLE BLAST", "Blast Off"), ("BLAST OFF", "Blast Off"), ("TEAM DEATHMATCH", "Team Deathmatch"), ("POWER SHIFT", "PowerShift"),
     ("POWERSHIFT", "PowerShift"), ("POINT BREAK", "Point Break"), ("QUICK CASH", "Quick Cash"), ("WORLD TOUR", "World Tour")]
        .into_iter()
        .find(|(w, _)| has(w))
        .map(|(_, m)| m)
}

/// Modes with ten players (5v5). With 11 or more names on the scoreboard it is none of them: Jingle Blast (the Blast Off
/// board) is 6v6, and its players are also on the PowerShift and Team Deathmatch boards, so counting alone got it wrong.
fn too_many_for(label: &str, ids: usize) -> bool {
    let l: String = label.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    ids >= 11 && matches!(l.as_str(), "powershift" | "teamdeathmatch")
}

fn keep_boards(store: Store, settings: Arc<Mutex<Settings>>, cache: RankedCache) {
    loop {
        std::thread::sleep(Duration::from_secs(10));
        if !settings.lock().unwrap().scanner || crate::system::game_pid().is_none() {
            continue;
        }
        let Some(ranked) = cache.lock().unwrap().clone() else { continue };
        for b in mode_boards(&ranked) {
            let fresh = store.lock().unwrap().get(&b.slug).is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(20 * 60));
            if fresh {
                continue;
            }
            match embark::fetch(&b.slug) {
                Ok(board) => {
                    store.lock().unwrap().insert(b.slug.clone(), (Instant::now(), Arc::new(board)));
                }
                Err(e) => crate::log::log(format!("lobby ranks: could not load {}: {e}", b.label())),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub enum ScanOut {
    Panel(Value),
    /// The scoreboard key was let go: fade the panel out.
    PanelHide,
    Note(String),
}

/// Blanks the app's own windows (pop-ups, the lobby panel) out of a screen picture, so the reader never reads them.
/// `px`: 4 bytes per pixel, `w` x `h`, taken at screen position (x0, y0).
fn mask_own_windows(px: &mut [u8], w: i32, h: i32, x0: i32, y0: i32) {
    let rects = *crate::overlay::OWN_RECTS.lock().unwrap();
    for (rx, ry, rw, rh) in rects.into_iter().flatten() {
        let (ax, ay) = ((rx - x0).max(0), (ry - y0).max(0));
        let (bx, by) = ((rx + rw - x0).min(w), (ry + rh - y0).min(h));
        for y in ay..by {
            let row = (y * w) as usize * 4;
            for x in ax..bx {
                let i = row + x as usize * 4;
                if i + 3 < px.len() {
                    px[i] = 0;
                    px[i + 1] = 0;
                    px[i + 2] = 0;
                }
            }
        }
    }
}

pub fn run(settings: Arc<Mutex<Settings>>, cache: RankedCache, stream: crate::watch::StreamShared, out: Box<dyn Fn(ScanOut) + Send>) {
    let store: Store = Arc::new(Mutex::new(HashMap::new()));
    {
        let (st, se, ca) = (store.clone(), settings.clone(), cache.clone());
        std::thread::Builder::new().name("lobby-boards".into()).spawn(move || keep_boards(st, se, ca)).ok();
    }
    let mut held = Duration::ZERO;
    let mut last: Option<Instant> = None;
    let mut pid: Option<u32> = None;
    let mut pid_checked: Option<Instant> = None;
    let mut own: Option<(Instant, Arc<Board>)> = None;
    let mut fetch_after: Option<Instant> = None;
    let mut key = KeyWatch { read: None, vk: 0x09, name: String::new() };
    // this key press: crossed the threshold, the panel is showing, readings tried, the next try; the last result
    let (mut pressed, mut shown, mut tries, mut next_try) = (false, false, 0u32, Instant::now());
    // the last panel of this match: when it was read (both clocks) and what it showed
    let mut last_panel: Option<(Instant, std::time::SystemTime, Value)> = None;
    // the last readings of this match: a name read once stays, even if the next reading misses it
    let mut earlier: Vec<(Instant, std::time::SystemTime, Vec<String>)> = vec![];
    loop {
        let (on, me, lobby_board, lobby_best) = {
            let s = settings.lock().unwrap();
            // holding the scoreboard key is a request, so lobby ranks works even while pop-ups are paused
            (s.scanner, s.player.clone(), s.lobby_board.clone(), s.lobby_best)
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
        // the ranked board, loaded while nobody waits for it: the first press of a session took seconds longer
        if !pressed && cache.lock().unwrap().is_none() && own.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1500)) && fetch_after.is_none_or(|t| Instant::now() >= t) {
            fetch_after = Some(Instant::now() + Duration::from_secs(60)); // not again and again without internet
            if let Ok(b) = crate::net::get_text(embark::BASE.trim_end_matches('/')).and_then(|h| embark::parse(&h)) {
                own = Some((Instant::now(), Arc::new(b)));
            }
        }
        let step = Duration::from_millis(50);
        let vk = key.key();
        if crate::system::key_down(vk) && crate::system::game_in_front(p) {
            held += step;
        } else {
            held = Duration::ZERO;
            if pressed {
                // let go: the panel fades out, like the scoreboard closing
                pressed = false;
                if shown {
                    shown = false;
                    out(ScanOut::PanelHide);
                }
            }
        }
        // the key went down: show the last reading of this match at once (a newer one follows). Not once the match is
        // over: the game saves DialogueHistory.sav when a match ends, so a panel older than that file belongs to a match
        // that is gone (Tab in the menus after a match showed the old lobby, 2026-12-14)
        if held >= Duration::from_millis(100) && !pressed {
            pressed = true;
            tries = 0;
            next_try = Instant::now();
            if last_panel.as_ref().is_some_and(|(_, at, _)| match_ended_since(*at)) {
                last_panel = None;
            }
            if let Some((t, _, v)) = &last_panel {
                if t.elapsed() < Duration::from_secs(90) {
                    out(ScanOut::Panel(v.clone()));
                    shown = true;
                }
            }
        }
        // a new reading: at most every 4 s; while the scoreboard is still opening, again after 150 ms (up to 5 tries)
        let due = pressed
            && tries < 5
            && Instant::now() >= next_try
            && (tries > 0 || last.is_none_or(|t| t.elapsed() > Duration::from_secs(4)));
        if due {
            tries += 1;
            next_try = Instant::now() + Duration::from_millis(150);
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
            let started = Instant::now();
            match (board, read_screen()) {
                (None, _) => {
                    crate::log::log("lobby ranks: could not load the ranked board");
                    out(ScanOut::Note("Could not load the ranked board".into()))
                }
                (_, Err(e)) => {
                    crate::log::log(format!("lobby ranks: {e}"));
                    out(ScanOut::Note(e))
                }
                (Some(b), Ok(lines)) => {
                    let mut lines = lines;
                    let st = store.lock().unwrap().clone();
                    let last_change = stream.lock().unwrap()["change"]["board"].as_str().map(|x| x.to_string());
                    earlier.retain(|(t, at, _)| t.elapsed() < Duration::from_secs(300) && !match_ended_since(*at));
                    let before: Vec<Vec<String>> = earlier.iter().map(|e| e.2.clone()).collect();
                    let look = |lines: &[String]| reading(lines, &before, &b, &st, &me, &lobby_board, lobby_best, last_change.as_deref());
                    let mut found = look(&lines);
                    let mut log_line = format!("{} rows, {}", lines.len(), found.log);
                    // names the first reading skipped (stats without a name): look at the name column again, bigger
                    let skipped = rows_without_id(&lines);
                    if found.panel.is_some() && skipped > 0 {
                        if let Some(p) = &found.panel {
                            if pressed {
                                out(ScanOut::Panel(p.clone()));
                                shown = true;
                            }
                        }
                        let t = Instant::now();
                        match read_names_closer() {
                            Ok(more) if !more.is_empty() => {
                                let before = found.ids;
                                lines.push("--- the name column again, bigger ---".into());
                                lines.extend(more);
                                found = look(&lines);
                                log_line += &format!("; {skipped} rows without a name, second look: {} more IDs ({} ms)", found.ids.saturating_sub(before), t.elapsed().as_millis());
                            }
                            Ok(_) => {}
                            Err(e) => log_line += &format!("; second look failed: {e}"),
                        }
                    }
                    let fresh = lines.clone();
                    // the last reading's text, only on this computer, replaced every time: shows exactly what was read
                    let _ = std::fs::write(crate::settings::data_dir().join("lobby-ranks-last.txt"), lines.join("\n"));
                    crate::log::log(format!("lobby ranks: {log_line}, {} ms", started.elapsed().as_millis()));
                    match found.panel {
                        Some(panel) => {
                            tries = 5; // done for this press
                            if pressed {
                                out(ScanOut::Panel(panel.clone()));
                                shown = true;
                            }
                            last_panel = Some((Instant::now(), std::time::SystemTime::now(), panel));
                            earlier.push((Instant::now(), std::time::SystemTime::now(), fresh));
                            if earlier.len() > 3 {
                                earlier.remove(0);
                            }
                        }
                        // the scoreboard was still opening, or Tab in the menus: try again in a moment while it is held.
                        // Two readings without a scoreboard while the last panel shows: not in a match, so it goes.
                        None => {
                            crate::log::log(format!("lobby ranks: no match scoreboard on screen ({} ids read)", found.ids));
                            if tries >= 2 && shown {
                                shown = false;
                                last_panel = None;
                                out(ScanOut::PanelHide);
                                crate::log::log("lobby ranks: not in a match, the last panel is hidden");
                            }
                        }
                    }
                }
            }
        }
        std::thread::sleep(step);
    }
}

/// The match the last panel came from is over: the game saved DialogueHistory.sav after it was read (the game writes
/// that file when a match ends; seen at every match end in the logs of 2026-12-14). Only the file's date is read.
fn match_ended_since(at: std::time::SystemTime) -> bool {
    crate::signals::save_dir()
        .and_then(|d| std::fs::metadata(d.join("DialogueHistory.sav")).ok())
        .and_then(|m| m.modified().ok())
        .is_some_and(|m| m > at)
}

/// What one reading of the screen gives: the panel (only on a real match scoreboard), the IDs read, a log line.
struct Reading {
    panel: Option<Value>,
    ids: usize,
    log: String,
}

/// Matches the text read from the screen with Ranked and every mode board, and builds the panel.
fn reading(lines: &[String], earlier: &[Vec<String>], b: &Board, st: &HashMap<String, (Instant, Arc<Board>)>, me: &str, lobby_board: &str, lobby_best: bool, last_change: Option<&str>) -> Reading {
    // whether this is a scoreboard, and how many are on it, says this reading alone; who they are, the earlier ones too
    let scan = match_lines(lines, &b.rows, me);
    let all: Vec<String> = if scan.is_scoreboard() { lines.iter().chain(earlier.iter().flatten()).cloned().collect() } else { lines.to_vec() };
    let scan = Scan { players: match_lines(&all, &b.rows, me).players, ..scan };
    let mut hits = vec![BoardHits { label: "Ranked".into(), ranked: true, unit: b.unit.clone(), players: scan.players.clone() }];
    if scan.is_scoreboard() {
        for m in mode_boards(b) {
            if let Some((_, mb)) = st.get(&m.slug) {
                let found = match_lines(&all, &mb.rows, me).players;
                hits.push(BoardHits { label: m.label(), ranked: false, unit: mb.unit.clone(), players: found });
            }
        }
    }
    // which mode: the setting, or (auto) the board most players here are on
    let auto = lobby_board.eq_ignore_ascii_case("auto");
    // the most names one reading of this match had: a single reading often misses one or two
    let most = earlier.iter().map(|e| match_lines(e, &[], me).ids).max().unwrap_or(0).max(scan.ids);
    let possible: Vec<BoardHits> = hits
        .iter()
        .filter(|h| !too_many_for(&h.label, most))
        .map(|h| BoardHits { label: h.label.clone(), ranked: h.ranked, unit: h.unit.clone(), players: h.players.clone() })
        .collect();
    let guess = match mode_on_screen(lines) {
        Some(m) => (hits.iter().find(|h| h.label.replace(' ', "").eq_ignore_ascii_case(&m.replace(' ', ""))).map_or(m.to_string(), |h| h.label.clone()), true),
        None => auto_board(&possible, last_change.filter(|l| !too_many_for(l, most))),
    };
    let chosen = match lobby_board.to_lowercase().as_str() {
        "auto" => guess.0.clone(),
        "ranked" => "Ranked".to_string(),
        _ => lobby_board.to_string(),
    };
    let sure = !auto || guess.1;
    let players = lobby_panel(&hits, &chosen, lobby_best);
    let log = format!(
        "{} player IDs, own ID {}, {} ranked, {} on any board ({} boards), mode {chosen}{}",
        scan.ids,
        if scan.me_seen { "seen" } else { "not seen" },
        scan.players.len(),
        players.len(),
        hits.len(),
        if auto { " (auto)" } else { "" }
    );
    let panel = scan.is_scoreboard().then(|| {
        let how = if !auto {
            chosen.clone()
        } else if sure {
            format!("{chosen}, the mode most of them are on")
        } else {
            format!("{chosen} is a guess: too few of them on one mode board")
        };
        let note = if lobby_best {
            format!("Read {} players. {how}, or their best other mode. Only top 10,000 players show up.", scan.ids)
        } else {
            format!("Read {} players. {how} only. Only top 10,000 players show up.", scan.ids)
        };
        json!({"players": players, "read": scan.ids, "note": note,
            "title": format!("LOBBY: {}{}", chosen.to_uppercase(), if sure { "" } else { "?" }), "chosen": chosen,
            "empty": format!("Nobody on this scoreboard is in a top 10,000{}.", if lobby_best { "" } else { " of this mode" })})
    });
    Reading { panel, ids: scan.ids, log }
}

/// The part of the screen the scoreboard is in: the middle, without the outer edges.
fn crop(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let (x0, y0) = (w / 10, h / 20);
    (x0, y0, w - 2 * x0, h - 2 * y0)
}

/// A picture of part of the screen (BGRA, 4 bytes per pixel), with the app's own windows blanked out.
#[cfg(windows)]
fn grab(x0: i32, y0: i32, cw: i32, ch: i32) -> Result<Vec<u8>, String> {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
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
        mask_own_windows(&mut px, cw, ch, x0, y0);
        Ok(px)
    }
}

#[cfg(windows)]
fn screen_size() -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// Windows' own text recognition on a BGRA picture: every word with its place, put back together into rows.
#[cfg(windows)]
fn ocr(mut px: Vec<u8>, mut w: usize, mut h: usize) -> Result<Vec<String>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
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
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w as i32, h as i32).map_err(|e| e.to_string())?;
    // English recognition reads the game's "#" best; German reads it as "Ä" (handled too). Use English when installed.
    let english = ["en-US", "en-GB"].iter().find_map(|tag| {
        let lang = windows::Globalization::Language::CreateLanguage(&windows::core::HSTRING::from(*tag)).ok()?;
        OcrEngine::IsLanguageSupported(&lang).ok().filter(|ok| *ok)?;
        OcrEngine::TryCreateFromLanguage(&lang).ok()
    });
    static SAID: std::sync::Once = std::sync::Once::new();
    let engine = match english {
        Some(e) => e,
        None => {
            SAID.call_once(|| {
                crate::log::log("lobby ranks: English text recognition is not installed, using the Windows language (reads # as other letters)")
            });
            OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| "Windows text recognition is not installed for your language".to_string())?
        }
    };
    let result = engine.RecognizeAsync(&bitmap).map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?;
    // every word with its place on the screen, then the rows put back together (see rows_from_words)
    let mut words = vec![];
    for line in result.Lines().map_err(|e| e.to_string())? {
        if let Ok(ws) = line.Words() {
            for w in ws {
                if let (Ok(t), Ok(r)) = (w.Text(), w.BoundingRect()) {
                    words.push((r.X, r.Y, r.Width, r.Height, t.to_string()));
                }
            }
        }
    }
    Ok(rows_from_words(&words))
}

#[cfg(windows)]
fn read_screen() -> Result<Vec<String>, String> {
    let (sw, sh) = screen_size();
    let (x0, y0, cw, ch) = crop(sw, sh);
    if cw <= 0 || ch <= 0 {
        return Err("No screen found".into());
    }
    let px = grab(x0, y0, cw, ch)?;
    if px.chunks_exact(4).step_by(97).all(|p| p[0] < 8 && p[1] < 8 && p[2] < 8) {
        return Err("The screen picture was black. Set THE FINALS to Windowed Fullscreen".into());
    }
    ocr(px, cw as usize, ch as usize)
}

/// A second look at the name column only (the left part of the scoreboard), twice as big. Short names next to the
/// platform icons ("NIX", "44", "RUDI") are sometimes skipped when the whole scoreboard is read at once.
#[cfg(windows)]
fn read_names_closer() -> Result<Vec<String>, String> {
    let (sw, sh) = screen_size();
    let (x0, y0, cw, ch) = crop(sw, sh);
    let nw = cw * 45 / 100;
    if nw <= 0 || ch <= 0 {
        return Ok(vec![]);
    }
    let px = grab(x0, y0, nw, ch)?;
    let max = windows::Media::Ocr::OcrEngine::MaxImageDimension().unwrap_or(2600) as i32;
    if nw * 2 <= max && ch * 2 <= max {
        ocr(double(&px, nw as usize, ch as usize), nw as usize * 2, ch as usize * 2)
    } else {
        ocr(px, nw as usize, ch as usize)
    }
}

#[cfg(target_os = "linux")]
fn read_names_closer() -> Result<Vec<String>, String> {
    // tesseract already reads every word on its own (--psm 11)
    Ok(vec![])
}

/// Doubles a BGRA picture (in-between pixels are the average of their neighbours), so small text reads better.
#[allow(dead_code)]
fn double(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (nw, nh) = (w * 2, h * 2);
    let mut out = vec![0u8; nw * nh * 4];
    let at = |x: usize, y: usize, c: usize| px[(y.min(h - 1) * w + x.min(w - 1)) * 4 + c] as u32;
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let (a, b, d, e) = (at(x, y, c), at(x + 1, y, c), at(x, y + 1, c), at(x + 1, y + 1, c));
                out[((2 * y) * nw + 2 * x) * 4 + c] = a as u8;
                out[((2 * y) * nw + 2 * x + 1) * 4 + c] = ((a + b) / 2) as u8;
                out[((2 * y + 1) * nw + 2 * x) * 4 + c] = ((a + d) / 2) as u8;
                out[((2 * y + 1) * nw + 2 * x + 1) * 4 + c] = ((a + b + d + e) / 4) as u8;
            }
        }
    }
    out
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

/// The game's window as KDE's window manager sees it (raw pixels through a pipe). On Wayland an X11 picture of the
/// screen is always black. KWin answers because our menu entry asks for it (system::menu_entry).
#[cfg(target_os = "linux")]
fn grab_kwin() -> Result<(Vec<u8>, i32, i32), String> {
    use std::io::Read as _;
    use zbus::zvariant::{Fd, OwnedValue, Value};
    let err = |e: zbus::Error| e.to_string();
    let conn = zbus::blocking::Connection::session().map_err(err)?;
    let (mut read, write) = std::io::pipe().map_err(|e| e.to_string())?;
    // read on its own thread, so a picture larger than the pipe never stalls
    let reader = std::thread::spawn(move || {
        let mut raw = Vec::new();
        read.read_to_end(&mut raw).map(|_| raw)
    });
    let options: HashMap<&str, Value> = HashMap::from([("native-resolution", Value::from(true))]);
    let owned = std::os::fd::OwnedFd::from(write);
    let reply = conn.call_method(
        Some("org.kde.KWin"), "/org/kde/KWin/ScreenShot2", Some("org.kde.KWin.ScreenShot2"), "CaptureActiveWindow", &(options, Fd::from(&owned)),
    );
    drop(owned); // or the reader would never see the end
    let reply = reply.map_err(err)?;
    let info: HashMap<String, OwnedValue> = reply.body().deserialize().map_err(err)?;
    drop(reply);
    let num = |k: &str| info.get(k).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| format!("no {k} in the answer"));
    let (w, h, stride, format) = (num("width")? as usize, num("height")? as usize, num("stride")? as usize, num("format")?);
    let raw = reader.join().map_err(|_| "reading the picture failed")?.map_err(|e| e.to_string())?;
    Ok((bgra(&raw, w, h, stride, format)?, w as i32, h as i32))
}

/// Pixels in one of Qt's 32-bit picture formats as BGRA without padding.
#[cfg(target_os = "linux")]
fn bgra(raw: &[u8], w: usize, h: usize, stride: usize, format: u32) -> Result<Vec<u8>, String> {
    let swap = match format {
        4..=6 => false,  // RGB32, ARGB32, ARGB32 premultiplied
        16..=18 => true, // RGBX8888, RGBA8888, RGBA8888 premultiplied
        _ => return Err(format!("picture format {format} not known")),
    };
    if w == 0 || h == 0 || stride < w * 4 || raw.len() < stride * (h - 1) + w * 4 {
        return Err("the picture is incomplete".into());
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for line in raw.chunks(stride).take(h) {
        for c in line[..w * 4].chunks_exact(4) {
            out.extend_from_slice(&if swap { [c[2], c[1], c[0], 255] } else { [c[0], c[1], c[2], 255] });
        }
    }
    Ok(out)
}

/// The scoreboard part of the screen as BGRA, with its size.
#[cfg(target_os = "linux")]
fn scoreboard_picture() -> Result<(Vec<u8>, i32, i32), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // only the game's own window, so our pop-ups are never in it
        let (px, w, h) = grab_kwin().map_err(|e| {
            crate::log::log(format!("lobby ranks: no picture from KWin: {e}"));
            "Lobby ranks can't read the screen on this desktop (it works on KDE Plasma and X11)".to_string()
        })?;
        let (x0, y0, cw, ch) = crop(w, h);
        let mut out = Vec::with_capacity((cw * ch * 4) as usize);
        for y in y0..y0 + ch {
            let a = ((y * w + x0) * 4) as usize;
            out.extend_from_slice(&px[a..a + (cw * 4) as usize]);
        }
        return Ok((out, cw, ch));
    }
    let (c, screen) = crate::system::x11_conn().ok_or("The scoreboard reader needs X11 or KDE Plasma")?;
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
    let mut data = img.data;
    mask_own_windows(&mut data, cw, ch, x0, y0);
    Ok((data, cw, ch))
}

/// Strips of the picture that are read at the same time: (first line, end, first own line, end of the own lines). They
/// overlap, so a row of text on a border is whole in one of them; a word counts in the strip its middle belongs to.
#[cfg(target_os = "linux")]
fn strips(h: usize, n: usize) -> Vec<(usize, usize, usize, usize)> {
    let over = h / 14;
    (0..n).map(|i| (i * h / n, (i + 1) * h / n)).map(|(a, b)| (a.saturating_sub(over), (b + over).min(h), a, b)).collect()
}

#[cfg(target_os = "linux")]
type Word = (f32, f32, f32, f32, String);

/// One strip of the BGRA picture through tesseract; the words with their place in the whole picture.
#[cfg(target_os = "linux")]
fn read_strip(data: &[u8], w: usize, (from, to, own_from, own_to): (usize, usize, usize, usize)) -> Result<Vec<Word>, String> {
    // write a PPM picture (no image library needed) and let tesseract read it
    let mut ppm = format!("P6\n{w} {}\n255\n", to - from).into_bytes();
    ppm.reserve((to - from) * w * 3);
    for p in data[from * w * 4..to * w * 4].chunks_exact(4) {
        ppm.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let path = std::env::temp_dir().join(format!("finals-data-scan-{}-{from}.ppm", std::process::id()));
    std::fs::write(&path, ppm).map_err(|e| e.to_string())?;
    let res = std::process::Command::new("tesseract").arg(&path).arg("stdout").args(["--psm", "11", "--oem", "1", "tsv"]).env("OMP_THREAD_LIMIT", "1").output();
    let _ = std::fs::remove_file(&path);
    let o = res.map_err(|_| "Install tesseract (tesseract-ocr) for the scoreboard reader on Linux".to_string())?;
    // tsv: level page block par line word left top width height conf text
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 12 || f[0] != "5" {
                return None;
            }
            let n = |i: usize| f[i].parse::<f32>().ok();
            let (y, h) = (n(7)? + from as f32, n(9)?);
            let mid = y + h / 2.0;
            (mid >= own_from as f32 && mid < own_to as f32).then_some((n(6)?, y, n(8)?, h, f[11].to_string()))
        })
        .collect())
}

#[cfg(target_os = "linux")]
pub fn read_screen() -> Result<Vec<String>, String> {
    let (data, cw, ch) = scoreboard_picture()?;
    let (w, h) = (cw as usize, ch as usize);
    // the names are in the left half. Only that: half the time, and more names are read right (measured 2026-12-25 on 96
    // names: 88 instead of 81). The rest only when the left half has no scoreboard in it
    let half = w / 2;
    let lines = read_picture(&columns(&data, w, 0, half), half, h)?;
    if embark_ids(&lines).len() >= 4 {
        return Ok(lines);
    }
    let mut all = lines;
    all.extend(read_picture(&columns(&data, w, half, w), w - half, h)?);
    Ok(all)
}

/// The columns `from` to `to` of a BGRA picture that is `w` wide, inverted: tesseract reads dark text better.
#[cfg(target_os = "linux")]
fn columns(px: &[u8], w: usize, from: usize, to: usize) -> Vec<u8> {
    px.chunks_exact(w * 4).flat_map(|line| line[from * 4..to * 4].iter().map(|b| 255 - b)).collect()
}

#[cfg(target_os = "linux")]
fn read_picture(data: &[u8], w: usize, h: usize) -> Result<Vec<String>, String> {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let n = if cores >= 8 { 4 } else if cores >= 4 { 3 } else { cores.min(2) };
    let parts: Vec<_> = std::thread::scope(|s| {
        let jobs: Vec<_> = strips(h, n).into_iter().map(|p| s.spawn(move || read_strip(data, w, p))).collect();
        jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err("the scoreboard reader stopped".into()))).collect()
    });
    let mut words = Vec::new();
    for p in parts {
        words.extend(p?);
    }
    Ok(rows_from_words(&words))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(rank: u32, name: &str, steam: &str, league: u32) -> Row {
        Row { rank, name: name.into(), steam: steam.into(), league: Some(league), score: 40000 - rank as i64, ..Default::default() }
    }

    #[test]
    fn only_whole_embark_ids_count() {
        let rows = vec![
            row(1, "perzzonTTV#5485", "perzzon", 21),
            row(168, "Junziv.TTV#4352", "Jun", 19),
            row(8880, "TheBigSplash#6897", "", 13),
            row(9891, "Splashhh#4412", "", 13),
            row(4000, "CheepieX#8383", "", 14),
        ];
        // the scoreboard from the bug report: team name THE BIG SPLASH, nobody ranked, own ID at the top
        let lines: Vec<String> = [
            "SCOREBOARD", "THE BIG SPLASH", "$20,000", "M [FLOPP] TTVKIANFLOPPAYT#3972 16 5 10 0", "L [404AM] OCAMS#0662 13 11 7 0",
            "M [R4G] DUBASER#4312", "L 1998FPS#1105", "L CHEEPIE#8383", "M [RGS] TULSKIYTOKAR#3792", "AZEZ #6061",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let toast = vec!["THE FINALS detected".to_string(), "Watching TTVKianFloppaYT#3972 for rank changes".to_string()];
        assert!(!match_lines(&toast, &rows, "TTVKianFloppaYT#3972").is_scoreboard());
        let scan = match_lines(&lines, &rows, "TTVKianFloppaYT#3972");
        assert!(scan.players.is_empty(), "{:?}", scan.players);
        assert!(scan.me_seen && scan.is_scoreboard());
        assert_eq!(scan.ids, 7);

        // ranked players found through OCR mistakes in the name and the number, never by name alone
        let lines: Vec<String> = ["[FPS] Junz1v.TTV#4352", "PERZZONTTV #54B5", "perzzon", "Splash", "TheBigSplash"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let scan = match_lines(&lines, &rows, "Junziv.TTV#4352");
        let names: Vec<&str> = scan.players.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["perzzonTTV#5485", "Junziv.TTV#4352"]);
        assert_eq!(scan.players[1]["me"], true);
        assert_eq!(scan.players[0]["league"], "ruby");
        assert!(scan.me_seen);
    }

    #[test]
    fn rows_put_back_together_and_every_id_form() {
        // what Windows hands back for two scoreboard rows: one piece per cell, the greyed #1234 apart from the name
        let w = |x: f32, y: f32, t: &str| (x, y, 40.0, 24.0, t.to_string());
        let pieces = vec![
            w(1180.0, 70.0, "16"), w(590.0, 68.0, "TTVKIANFLOPPAYT"), w(795.0, 69.0, "#3972"), w(530.0, 70.0, "FLOPP"),
            w(480.0, 70.0, "M"), w(1280.0, 71.0, "5"), w(595.0, 128.0, "OCAMS"), w(680.0, 128.0, "0662"), w(1180.0, 129.0, "13"),
            w(280.0, 190.0, "THE"), w(330.0, 191.0, "BIG"), w(380.0, 190.0, "SPLASH"),
        ];
        let rows = rows_from_words(&pieces);
        assert_eq!(rows, vec!["M FLOPP TTVKIANFLOPPAYT #3972 16 5", "OCAMS 0662 13", "THE BIG SPLASH"]);
        let ids = embark_ids(&rows);
        assert!(ids.iter().any(|(n, d)| n == &norm("TTVKIANFLOPPAYT") && d == "3972"));
        assert!(ids.iter().any(|(n, d)| n == "ocams" && d == "0662"));
        // glued, H for #, and words that only look like numbers
        let ids = embark_ids(&["DUBASER4312 10 6".to_string(), "AZEZ H6061".to_string(), "BOSS BOSS 12".to_string()]);
        assert!(ids.iter().any(|(n, d)| n == "dubaser" && d == "4312"));
        assert!(ids.iter().any(|(n, d)| n == "azez" && d == "6061"));
        assert!(!ids.iter().any(|(n, _)| n.contains("boss")));
        // the whole row set is a scoreboard with the own ID seen
        let rows_all: Vec<String> = ["M FLOPP TTVKIANFLOPPAYT #3972 16 5 10 0", "L OCAMS 0662 13 11 7 0", "M R4G DUBASER #4312 10 6 7 0",
            "L 1998FPS 1105 6 7 10 0", "THE BIG SPLASH $20,000"].iter().map(|s| s.to_string()).collect();
        let scan = match_lines(&rows_all, &[row(8880, "TheBigSplash#6897", "", 13)], "TTVKianFloppaYT#3972");
        assert!(scan.me_seen && scan.is_scoreboard() && scan.players.is_empty(), "ids {} me {}", scan.ids, scan.me_seen);
    }

    #[test]
    fn twelve_players_are_not_power_shift() {
        // a real Jingle Blast match, 2026-12-25: shown as PowerShift, because more of its players are on that board
        assert!(too_many_for("PowerShift", 12) && too_many_for("Power Shift", 11) && too_many_for("Team Deathmatch", 12));
        assert!(!too_many_for("PowerShift", 10) && !too_many_for("Blast Off", 12) && !too_many_for("Ranked", 12));
        let l = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(mode_on_screen(&l(&["Jingle Blast", "OCAMS#0662 13"])), Some("Blast Off"));
        assert_eq!(mode_on_screen(&l(&["M POWERSHIFT#0662 13", "SCOREBOARD"])), None);
        let ids: Vec<String> = (0..12).map(|i| format!("PLAYER{}#{:04}", (b'A' + i) as char, 1000 + i as u32 * 7)).collect();
        let on = |n: usize| Board { rows: ids.iter().take(n).enumerate().map(|(i, id)| row(i as u32 + 1, id, "", 1)).collect(), ..Default::default() };
        let mut ranked = on(0);
        ranked.info.season = 12;
        let b = |slug: &str, name: &str| embark::BoardInfo { slug: slug.into(), name: name.into(), season: 12, ..Default::default() };
        ranked.live = vec![b("s12ps", "PowerShift"), b("s12bo", "Blast Off")];
        let st: HashMap<String, (Instant, Arc<Board>)> = HashMap::from([("s12ps".into(), (Instant::now(), Arc::new(on(6)))), ("s12bo".into(), (Instant::now(), Arc::new(on(3))))]);
        assert_eq!(reading(&ids, &[], &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "Blast Off");
        assert_eq!(reading(&ids[..10], &[], &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "PowerShift");
        // this reading missed two, an earlier one of the match had all twelve
        assert_eq!(reading(&ids[..10], &[ids.clone()], &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "Blast Off");
    }
    #[test]
    fn the_real_german_windows_reading() {
        // lobby-ranks-last.txt from a real match on German Windows, 2026-12-14 12:59 (the "#" read as "Ä", "$*", "i*")
        let lines: Vec<String> = [
            "o STANDARD155UE", "COMBAT SUPPORT OBJECTIVE", "FLOPP TTVKlANFLOPPAYTÄ3972 2,221 25", "M GOTCHASLlMÄ4021 394",
            "THE KINGFISH L ZP01ASTÄ4194 9 1,242 60", "M MR.BUKKAKERÄ1334 9 1,003 50", "M TACTICALSTARÄ1080 601 85",
            "ZI-IT MAITREYODA$*O 2,599 92", "M NOTABLETREEi*2 875", "VI", "THE LIVE WIRES L DARKS311D$*6 580", "$0",
            "M JOKER1774Ä9 1,423", "CHOAS BAJOJAJOÄO 9 958 135",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows = vec![
            row(4000, "MaitreYoda#0115", "", 16),
            row(7000, "NotableTree#2726", "", 14),
            row(7100, "NotableTree#2999", "", 14), // same name, also starts with 2: cannot tell, so not shown
            row(9000, "Joker1774#9811", "", 13),
            row(5000, "Gotchaslim#4021", "", 15),
            row(100, "TheKingfish#1111", "", 21), // team name, never a player
        ];
        let scan = match_lines(&lines, &rows, "TTVKianFloppaYT#3972");
        let names: Vec<&str> = scan.players.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["MaitreYoda#0115", "Gotchaslim#4021", "Joker1774#9811"]);
        assert!(scan.me_seen, "own ID read as TTVKlANFLOPPAYTÄ3972");
        assert!(scan.is_scoreboard());
        assert!(scan.ids >= 8, "{}", scan.ids);
    }

    #[test]
    fn lobby_shows_the_chosen_mode_or_the_best_other() {
        let p = |name: &str, rank: u64, league: &str| json!({"name": name, "rank": rank, "score": 1000, "club": "", "me": false,
            "league": league, "leagueName": if league.is_empty() { "" } else { "Diamond 2" }});
        let hits = vec![
            BoardHits { label: "Ranked".into(), ranked: true, unit: "RS".into(), players: vec![p("A#1", 500, "diamond-2"), p("B#2", 9000, "gold-1")] },
            BoardHits { label: "Team Deathmatch".into(), ranked: false, unit: "points".into(), players: vec![p("A#1", 40, ""), p("C#3", 1200, "")] },
            BoardHits { label: "Blast Off".into(), ranked: false, unit: "points".into(), players: vec![p("D#4", 77, ""), p("B#2", 300, "")] },
        ];
        let out = lobby_panel(&hits, "Team Deathmatch", true);
        let rows: Vec<(String, String, bool)> = out.iter().map(|v| (v["name"].as_str().unwrap().into(), v["board"].as_str().unwrap().into(), v["best"].as_bool().unwrap())).collect();
        // on TDM first (by TDM rank), then the others with their best board
        assert_eq!(rows, vec![
            ("A#1".into(), "Team Deathmatch".into(), false), ("C#3".into(), "Team Deathmatch".into(), false),
            ("D#4".into(), "Blast Off".into(), true), ("B#2".into(), "Blast Off".into(), true),
        ]);
        assert_eq!(out[0]["also"], "Ranked Diamond 2 #500");
        assert_eq!(out[0]["league"], "diamond-2");
        // only the chosen mode
        assert_eq!(lobby_panel(&hits, "Team Deathmatch", false).len(), 2);
        assert_eq!(lobby_panel(&hits, "Ranked", false).len(), 2);
    }

    #[test]
    fn the_lobby_from_2026_12_14() {
        // the real TDM lobby: the reader skipped RUDI, NIX and 44 the first time; "44" is a name of only numbers
        let first: Vec<String> = [
            "BOARD COMBAT SUPPORT OBJECTIVE", "FLOPP TTVKlANFLOPPAYTÄ3972 15 17 10,584 85", "10 11 13 7,025 788", "MANUL #0879 9 11 10 13 7,599 2,744",
            "WANTEDÄ9067 9 12 15 10,134 210", "AWPEXX#4012 9 4,096", "16 10 15 9,589 629", "PLEZ NALPEX$*O 9 11 19 15 9,784 35", "12 13 8,475 447",
            "LOVEDOUBLECASW*06 9 17 13 8,745", "ANIE ACINONÄ83 9 15 14 11 10,235 3,865",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(rows_without_id(&first), 3);
        let again: Vec<String> = ["M RUDI#3659", "M NIX#6852", "JPOP 44#1622"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rows_without_id(&again), 0);
        let ids = embark_ids(&again);
        assert!(ids.contains(&("44".into(), "1622".into())), "{ids:?}");
        // numbers alone are never a name: stats, money, "10 1234"
        assert!(embark_ids(&["10 11 13 7,025 788".to_string(), "$10,000".to_string(), "12 1622".to_string()]).is_empty());
        let rows = vec![row(9282, "Rudi#3659", "", 16), row(624, "Nix#6852", "", 0), row(8560, "44#1277", "", 0), row(3000, "44#1622", "", 0)];
        let mut all = first.clone();
        all.extend(again);
        let scan = match_lines(&all, &rows, "TTVKianFloppaYT#3972");
        let names: Vec<&str> = scan.players.iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Nix#6852", "44#1622", "Rudi#3659"]);
    }

    #[test]
    fn auto_takes_the_mode_most_players_are_on() {
        let p = |name: &str| json!({"name": name, "rank": 1, "score": 1, "club": "", "me": false, "league": "", "leagueName": ""});
        let hits = |r: usize, t: usize, b: usize| {
            vec![
                BoardHits { label: "Ranked".into(), ranked: true, unit: "RS".into(), players: (0..r).map(|i| p(&format!("R{i}"))).collect() },
                BoardHits { label: "Team Deathmatch".into(), ranked: false, unit: "points".into(), players: (0..t).map(|i| p(&format!("T{i}"))).collect() },
                BoardHits { label: "Blast Off".into(), ranked: false, unit: "points".into(), players: (0..b).map(|i| p(&format!("B{i}"))).collect() },
            ]
        };
        // the lobby of 2026-12-14: 5 on TDM, 4 on Blast Off, 1 on Ranked
        assert_eq!(auto_board(&hits(1, 5, 4), None), ("Team Deathmatch".into(), true));
        assert_eq!(auto_board(&hits(1, 5, 4), Some("Ranked")), ("Team Deathmatch".into(), true));
        // the TDM lobby of 2026-12-14 that read 2 on Blast Off, 1 on TDM: thin lead, own last mode wins
        assert_eq!(auto_board(&hits(0, 1, 2), Some("Team Deathmatch")), ("Team Deathmatch".into(), false));
        assert_eq!(auto_board(&hits(0, 1, 2), None), ("Blast Off".into(), false));
        assert_eq!(auto_board(&hits(0, 0, 2), None), ("Blast Off".into(), true));
        // a tie: the player's own last mode, then Ranked
        assert_eq!(auto_board(&hits(3, 3, 3), Some("Blast Off")).0, "Blast Off");
        assert_eq!(auto_board(&hits(3, 3, 1), None).0, "Ranked");
        // nobody found
        assert_eq!(auto_board(&hits(0, 0, 0), Some("Team Deathmatch")), ("Team Deathmatch".into(), false));
        assert_eq!(auto_board(&hits(0, 0, 0), None), ("Ranked".into(), false));
    }

    #[test]
    fn event_boards_are_not_modes() {
        let b = |slug: &str, name: &str, kind: u32| embark::BoardInfo { slug: slug.into(), name: name.into(), kind, season: 12 };
        assert!(is_mode_board(&b("s12tdm", "Team Deathmatch", 14), 12));
        assert!(is_mode_board(&b("s12bo", "Blast Off", 15), 12));
        assert!(!is_mode_board(&b("orf", "Örf", 6), 12));
        assert!(!is_mode_board(&b("s12s", "Sponsor", 7), 12));
        assert!(!is_mode_board(&b("s12", "Season 12", 1), 12));
        assert!(!is_mode_board(&b("s11tdm", "Team Deathmatch", 14), 12));
    }

    #[test]
    fn doubling_keeps_the_picture() {
        let px = vec![0u8, 0, 0, 255, 200, 200, 200, 255];
        let d = double(&px, 2, 1);
        assert_eq!(d.len(), 4 * 2 * 4);
        assert_eq!(&d[0..4], &[0, 0, 0, 255]);
        assert_eq!(&d[4..8], &[100, 100, 100, 255]);
        assert_eq!(&d[8..12], &[200, 200, 200, 255]);
    }

    #[test]
    fn menus_are_not_a_scoreboard() {
        let rows = vec![row(3, "RubyGuy#1234", "", 21)];
        // the ranked leaderboard in the game's menu: ranked names with numbers, but not the player's own
        let lines: Vec<String> = ["LEADERBOARD", "RUBY", "RubyGuy#1234 51,000"].iter().map(|s| s.to_string()).collect();
        let scan = match_lines(&lines, &rows, "TTVKianFloppaYT#3972");
        assert_eq!(scan.players.len(), 1);
        assert!(!scan.is_scoreboard());
        // one wrong letter is fine only in longer names, and never in the number
        assert!(match_lines(&["RubyGuy#1235".to_string()], &rows, "").players.is_empty());
        assert!(match_lines(&["RubyGux#1234".to_string()], &rows, "").players.len() == 1);
        assert!(match_lines(&["Ruby#1234".to_string()], &rows, "").players.is_empty());
    }

    #[test]
    fn scoreboard_key_from_the_game_file() {
        fn name(s: &str) -> Vec<u8> {
            let mut v = ((s.len() + 1) as i32).to_le_bytes().to_vec();
            v.extend_from_slice(s.as_bytes());
            v.push(0);
            v
        }
        let mut f = b"GVAS....".to_vec();
        for w in ["ActionName", "NameProperty", "Jump", "KeyName", "NameProperty", "SpaceBar", "ActionName", "NameProperty",
                  "ShowScoreboard", "bShift", "BoolProperty", "KeyName", "NameProperty", "CapsLock"] {
            f.extend(name(w));
            f.extend_from_slice(&[0, 0, 0]);
        }
        assert_eq!(scoreboard_binding(&f).as_deref(), Some("CapsLock"));
        assert_eq!(scoreboard_binding(b"GVAS nothing here"), None);
        assert_eq!(ue_key_to_vk("Tab"), Some(0x09));
        assert_eq!(ue_key_to_vk("CapsLock"), Some(0x14));
        assert_eq!(ue_key_to_vk("Q"), Some(b'Q' as u16));
        assert_eq!(ue_key_to_vk("Four"), Some(0x34));
        assert_eq!(ue_key_to_vk("F5"), Some(0x74));
        assert_eq!(ue_key_to_vk("ThumbMouseButton2"), Some(0x06));
        assert_eq!(ue_key_to_vk("Gamepad_FaceButton_Bottom"), None);
    }

    #[test]
    fn own_windows_are_blanked_out_of_the_picture() {
        *crate::overlay::OWN_RECTS.lock().unwrap() = [None, Some((110, 210, 20, 10))];
        let (w, h) = (40, 30);
        let mut px = vec![200u8; (w * h * 4) as usize];
        // the picture starts at screen position (100, 200): the panel covers x 10..30, y 10..20 in it
        mask_own_windows(&mut px, w, h, 100, 200);
        let at = |x: i32, y: i32| px[((y * w + x) * 4) as usize];
        assert_eq!(at(10, 10), 0);
        assert_eq!(at(29, 19), 0);
        assert_eq!(at(9, 10), 200);
        assert_eq!(at(30, 19), 200);
        assert_eq!(at(15, 20), 200);
        *crate::overlay::OWN_RECTS.lock().unwrap() = [None, None];
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kwin_pictures_become_bgra() {
        let raw = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9];
        assert_eq!(bgra(&raw, 1, 2, 8, 5).unwrap(), [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(bgra(&raw, 1, 2, 8, 17).unwrap(), [3, 2, 1, 255, 6, 5, 4, 255]);
        assert!(bgra(&raw, 1, 3, 8, 5).is_err() && bgra(&raw, 1, 2, 8, 30).is_err());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn strips_cover_every_line_once() {
        for n in 1..=3 {
            let p = strips(1296, n);
            assert_eq!((p[0].2, p[n - 1].3), (0, 1296));
            assert!(p.windows(2).all(|q| q[0].3 == q[1].2 && q[0].1 > q[1].2 && q[1].0 < q[0].3));
        }
    }

    /// FD_PICTURE=file.ppm (P6): reads it whole and in strips, prints both times
    #[cfg(target_os = "linux")]
    #[test]
    fn strips_read_the_same_names() {
        let Some(f) = std::env::var_os("FD_PICTURE") else { return };
        let raw = std::fs::read(f).unwrap();
        let head: Vec<&[u8]> = raw.splitn(4, |b| *b == b'\n').collect();
        let size: Vec<usize> = String::from_utf8_lossy(head[1]).split(' ').map(|x| x.parse().unwrap()).collect();
        let px: Vec<u8> = head[3].chunks_exact(3).flat_map(|c| [c[2], c[1], c[0], 255]).collect();
        let names = |l: &[String]| { let mut v: Vec<String> = embark_ids(l).into_iter().map(|x| format!("{x:?}")).collect(); v.sort(); v };
        let t = Instant::now();
        let whole = rows_from_words(&read_strip(&px, size[0], (0, size[1], 0, size[1])).unwrap());
        let one = t.elapsed();
        let t = Instant::now();
        let parts = read_picture(&px, size[0], size[1]).unwrap();
        println!("whole {one:?}, strips {:?}, {} names", t.elapsed(), names(&parts).len());
        assert_eq!(names(&whole), names(&parts));
    }

    #[test]
    fn halving_averages() {
        let px = vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(half(&px, 2, 2), vec![127, 127, 127, 255]);
    }
}

/// Measures the reader on pictures of whole screens: BENCH=folder cargo test --release bench_reader -- --ignored --nocapture
/// (b0.ppm, b1.ppm ... and truth.json with the Embark IDs in each)
#[cfg(all(test, target_os = "linux"))]
mod bench {
    use super::*;
    #[test]
    #[ignore]
    fn bench_reader() {
        let dir = std::path::PathBuf::from(std::env::var("BENCH").unwrap());
        let truth: Vec<Vec<String>> = serde_json::from_str(&std::fs::read_to_string(dir.join("truth.json")).unwrap()).unwrap();
        for new in [false, true] {
            let (mut hit, mut all, t) = (0, 0, Instant::now());
            for (k, ids) in truth.iter().enumerate() {
                let raw = std::fs::read(dir.join(format!("b{k}.ppm"))).unwrap();
                let (w, h) = (2560usize, 1440usize);
                let px = &raw[raw.len() - w * h * 3..];
                let (x0, y0, cw, ch) = crop(w as i32, h as i32);
                let mut c = vec![];
                for y in y0..y0 + ch {
                    for x in x0..x0 + cw {
                        let i = (y as usize * w + x as usize) * 3;
                        c.extend_from_slice(&[px[i + 2], px[i + 1], px[i], 255]);
                    }
                }
                let (cw, ch) = (cw as usize, ch as usize);
                let lines = if new { read_picture(&columns(&c, cw, 0, cw / 2), cw / 2, ch) } else { read_picture(&c, cw, ch) }.unwrap();
                let rows: Vec<Row> = ids.iter().enumerate().map(|(i, n)| Row { rank: i as u32 + 1, name: n.clone(), ..Default::default() }).collect();
                hit += match_lines(&lines, &rows, "").players.len();
                all += ids.len();
            }
            println!("{}: {hit} of {all} players, {} ms each", if new { "name column" } else { "whole board" }, t.elapsed().as_millis() / truth.len() as u128);
        }
    }
}
