//! The scoreboard scanner (off by default, experimental). While THE FINALS is in front and the scoreboard key is held, it takes a
//! picture of the screen, like a screenshot tool, reads the mode (title.rs) and the names (reader.rs) in it and looks the names up in
//! the public leaderboards the app already downloaded. It never reads or changes the game itself. README.md in this folder explains it.
//!
//! One way of reading since 1.17 (before: "Light" and "Live"): the whole scoreboard is read once. While the key stays down a new
//! picture is only compared with the last one (a few thousandths of a second), and when a name changed, only those rows are read again.

use crate::embark::{self, Board, Row};
use crate::settings::Settings;
use crate::title::Mode;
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

/// Stands before a word that has a club tag glued to it whose end was not read ("[FLOPPNAME#1234")
const GLUED: char = '\u{1}';

/// Without the club tags: "[CLUB] Name" -> "Name". A tag has at most 5 letters, and one of its brackets is often misread: then only
/// the tag goes, never the rest of the row (the player's own row was lost like that on 4 of 5 real screens, 2026-12-29).
fn strip_tags(line: &str) -> String {
    let cs: Vec<char> = line.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < cs.len() {
        match cs[i] {
            '[' => {
                let rest = &cs[i + 1..];
                let end = rest.iter().take(8).position(|c| matches!(c, ']' | '[' | '#'));
                let space = rest.iter().take(8).position(|c| c.is_whitespace());
                out.push(' ');
                i += 1 + match (end, space) {
                    (Some(e), _) if rest[e] == ']' => e + 1,
                    (_, Some(n)) => n,
                    _ => { out.push(GLUED); 0 }
                };
                continue;
            }
            // the "[" was not read: what stands before it in this word is the tag
            ']' => {
                let word = out.rfind(' ').map_or(0, |n| n + 1);
                if (1..=7).contains(&out[word..].chars().count()) { out.truncate(word) }
                out.push(' ');
            }
            c => out.push(c),
        }
        i += 1;
    }
    out.trim().to_string()
}

/// What a word before the "#" can mean: itself, without the rank score glued to its front ("25,285NAME"), and when the end of a club
/// tag was not read, without its first 2 to 6 characters. A wrong guess does no harm: only a whole Embark ID with its number counts.
fn guesses(word: &str) -> Vec<String> {
    let bare = word.trim_start_matches(GLUED);
    let mut out = vec![bare.to_string()];
    let score = bare.trim_start_matches(|c: char| c.is_ascii_digit() || c == ',');
    if bare[..bare.len() - score.len()].contains(',') {
        // the score has 3 digits after its comma, whatever follows them belongs to the name
        let after: String = bare[bare.find(',').map_or(0, |n| n + 1)..].chars().skip(3).collect();
        out.push(after);
    }
    if word.starts_with(GLUED) {
        out.extend((2..=6).map(|n| bare.chars().skip(n).collect::<String>()).filter(|w| w.chars().count() >= 3));
    }
    out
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
#[cfg(test)]
pub fn rows_from_words(words: &[(f32, f32, f32, f32, String)]) -> Vec<String> {
    texts(&lines_from_words(words))
}

/// One line of text and where it stands: its middle and its height, in pixels of the picture
#[derive(Clone, Debug)]
pub struct Line {
    y: f32,
    h: f32,
    text: String,
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(|l| l.text.clone()).collect()
}

fn lines_from_words(words: &[(f32, f32, f32, f32, String)]) -> Vec<Line> {
    let mut ws: Vec<&(f32, f32, f32, f32, String)> = words.iter().filter(|w| !w.4.trim().is_empty() && w.3 > 0.0).collect();
    ws.sort_by(|a, b| (a.1 + a.3 / 2.0).total_cmp(&(b.1 + b.3 / 2.0)));
    let mut rows: Vec<(f32, f32, Vec<&(f32, f32, f32, f32, String)>)> = vec![]; // (center, height, pieces)
    for w in ws {
        let c = w.1 + w.3 / 2.0;
        // a big title beside the scoreboard (a contract) is no part of its rows, and must not cut one in two
        match rows.iter_mut().rev().take(4).find(|(rc, rh, _)| (c - *rc).abs() <= 0.5 * rh.max(w.3) && rh.max(w.3) < 1.7 * rh.min(w.3)) {
            Some((rc, rh, pieces)) => {
                pieces.push(w);
                *rc = pieces.iter().map(|p| p.1 + p.3 / 2.0).sum::<f32>() / pieces.len() as f32;
                *rh = rh.max(w.3);
            }
            _ => rows.push((c, w.3, vec![w])),
        }
    }
    rows.into_iter()
        .map(|(y, h, mut pieces)| {
            pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
            Line { y, h, text: pieces.iter().map(|p| p.4.trim()).collect::<Vec<_>>().join(" ") }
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
            for name in guesses(&name) {
            let n = norm(name.trim_end_matches(is_hash));
            if n.chars().count() >= 2 && (numbers_ok || n.chars().any(|c| c.is_alphabetic())) && !out.contains(&(n.clone(), d.clone())) {
                out.push((n, d.clone()));
            }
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
#[cfg(test)]
pub fn rows_without_id(lines: &[String]) -> usize {
    lines.iter().filter(|l| only_numbers(l)).count()
}

fn only_numbers(l: &String) -> bool {
    let numbers = l
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_digit() || c == ','))
        .count();
    numbers >= 2 && embark_ids(std::slice::from_ref(l)).is_empty()
}

/// Where rows stand that have numbers but no name: (top, bottom). A row whose name was read as a line of its own is not one of them.
fn nameless_rows(lines: &[Line]) -> Vec<(f32, f32)> {
    let named: Vec<&Line> = lines.iter().filter(|l| !embark_ids(std::slice::from_ref(&l.text)).is_empty()).collect();
    lines
        .iter()
        .filter(|l| only_numbers(&l.text) && !named.iter().any(|n| (n.y - l.y).abs() < 0.9 * n.h.max(l.h)))
        .map(|l| (l.y - 1.6 * l.h, l.y + 1.6 * l.h))
        .collect()
}

/// Which earlier readings of a match still count. Every row had its name: only the last one, so whoever left is gone with the second
/// reading without him. Rows without a name: all, one of them may be in there.
fn still_count(earlier: &[Vec<String>], nameless: usize) -> &[Vec<String>] {
    if nameless == 0 { &earlier[earlier.len().saturating_sub(1)..] } else { earlier }
}

/// Somebody from the last reading is not in this one: he left, or this reading missed him.
fn somebody_missing(now: &[String], last: Option<&Vec<String>>) -> bool {
    let ids = embark_ids(now);
    last.is_some_and(|l| embark_ids(l).iter().any(|(n, x)| !ids.iter().any(|(m, y)| same_name(m, n) && (x.starts_with(y.as_str()) || y.starts_with(x.as_str())))))
}

/// Two scoreboards with (nearly) no number in common are two matches. Too few names read: nothing can be said.
fn other_lobby(now: &[String], last: &[String]) -> bool {
    let numbers = |l: &[String]| embark_ids(l).into_iter().map(|i| i.1).filter(|d| d.len() == 4).collect::<std::collections::HashSet<_>>();
    let (a, b) = (numbers(now), numbers(last));
    a.len() >= 6 && b.len() >= 6 && a.intersection(&b).count() <= 2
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
            // the club tag stuck to the name ("gTOTOCHIC#0290", "D9DAELTAM#1169"): the number is right and the end is a whole name
            let tagged = || {
                cands.iter().copied().filter_map(|i| {
                    let (rn, _) = split(&rows[i].name)?;
                    let extra = n.chars().count().checked_sub(rn.chars().count())?;
                    (rn.chars().count() >= 4 && (1..=8).contains(&extra) && n.ends_with(&rn)).then_some((extra, i))
                }).min()
            };
            let Some((_, best)) = hit.or_else(tagged) else { continue };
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
    crate::keybinds::changed(data).into_iter().find(|(a, k)| a.to_ascii_lowercase().contains("scoreboard") && k != "None").map(|(_, k)| k)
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
    ranked.live.iter().filter(|b| is_mode_board(b, ranked.info.season) && crate::modes::playable(&b.slug)).cloned().collect()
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
        crate::modes::refresh();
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

/// While the key stays down: how long until the next look at the scoreboard
const LOOK: Duration = Duration::from_millis(400);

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
    let mut pid: Option<u32> = None;
    let mut pid_checked: Option<Instant> = None;
    let mut own: Option<(Instant, Arc<Board>)> = None;
    let mut fetch_after: Option<Instant> = None;
    let mut key = KeyWatch { read: None, vk: 0x09, name: String::new() };
    // this key press: crossed the threshold, the panel is showing, readings tried, the next try; the last result
    let (mut pressed, mut shown, mut tries, mut next_try) = (false, false, 0u32, Instant::now());
    // the next reading of a press that already gave a panel, and how many of those saw no scoreboard
    let (mut again, mut blind): (Option<Instant>, u32) = (None, 0);
    // the last panel of this match: when it was read (both clocks) and what it showed
    let mut last_panel: Option<(Instant, std::time::SystemTime, Value)> = None;
    // the last readings of this match: a name read once stays, even if the next reading misses it
    let mut earlier: Vec<(Instant, std::time::SystemTime, Vec<String>)> = vec![];
    // the letters in the picture that was read last, and what they said
    let mut last_read: Option<(Letters, Vec<Line>)> = None;
    // the mode this match's scoreboard said: a match has only one
    let mut mode: Option<(Instant, std::time::SystemTime, Mode)> = None;
    // the next reading looks at everything again
    let mut whole = false;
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
            (again, blind) = (None, 0);
            next_try = Instant::now();
            if last_panel.as_ref().is_some_and(|(_, at, _)| match_ended_since(*at)) {
                last_panel = None;
                last_read = None;
            }
            if let Some((t, _, v)) = &last_panel {
                if t.elapsed() < Duration::from_secs(90) {
                    out(ScanOut::Panel(v.clone()));
                    shown = true;
                }
            }
        }
        // a new reading: while the scoreboard is still opening, again after 150 ms (up to 5 tries). After a panel: a look every
        // 400 ms while the key stays down, which reads only what changed
        let more = pressed && again.is_some_and(|t| Instant::now() >= t);
        let due = pressed && again.is_none() && tries < 5 && Instant::now() >= next_try;
        if due || more {
            tries += u32::from(!more);
            again = None;
            next_try = Instant::now() + Duration::from_millis(150);
            let started = Instant::now();
            let picture = match Seen::take() {
                Ok(p) => p,
                Err(e) => {
                    crate::log::log(format!("lobby ranks: {e}"));
                    out(ScanOut::Note(e));
                    std::thread::sleep(step);
                    continue;
                }
            };
            let letters = picture.letters();
            let row = picture.screen.1 as f32 * 0.016;
            let parts = last_read.as_ref().filter(|_| !whole).and_then(|(l, _)| l.changed(&letters, row));
            let same = parts.as_ref().is_some_and(|p| p.is_empty());
            // nothing changed and nobody is looked for: done, this look cost next to nothing
            if same && more && shown {
                again = Some(Instant::now() + LOOK);
                std::thread::sleep(step);
                continue;
            }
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
            let Some(b) = board else {
                crate::log::log("lobby ranks: could not load the ranked board");
                out(ScanOut::Note("Could not load the ranked board".into()));
                std::thread::sleep(step);
                continue;
            };
            let how = if same { "same" } else if parts.is_some() { "part" } else { "all" };
            let mut lines = match (&last_read, &parts) {
                (Some((_, old)), Some(parts)) => patch(old, parts, |p| picture.part(p, 1.0)),
                _ => picture.lines(),
            };
            whole = false;
            // the title: once for every press, until it was read in this match
            if mode.as_ref().is_some_and(|(t, at, _)| t.elapsed() > Duration::from_secs(40 * 60) || match_ended_since(*at)) {
                mode = None;
            }
            let mut title = String::new();
            if !more || mode.is_none() {
                title = picture.title();
                if let Some(m) = crate::title::mode(&title) {
                    mode = Some((Instant::now(), std::time::SystemTime::now(), m));
                }
            }
            let said = mode.as_ref().map(|m| m.2);
            let st = store.lock().unwrap().clone();
            let last_change = stream.lock().unwrap()["change"]["board"].as_str().map(|x| x.to_string());
            earlier.retain(|(t, at, _)| t.elapsed() < Duration::from_secs(300) && !match_ended_since(*at));
            // almost nobody from the last reading is here: another match, so nobody from there stays
            if earlier.last().is_some_and(|e| other_lobby(&texts(&lines), &e.2)) {
                earlier.clear();
            }
            let before: Vec<Vec<String>> = earlier.iter().map(|e| e.2.clone()).collect();
            // the most names one reading of this match had: a single reading often misses one or two
            let most = before.iter().map(|e| match_lines(e, &[], &me).ids).max().unwrap_or(0);
            let look = |lines: &[Line], nameless: usize| reading(&texts(lines), said, still_count(&before, nameless), most, &b, &st, &me, &lobby_board, lobby_best, last_change.as_deref());
            // rows with numbers but without a name: what is known already shows, then only those rows are read again, bigger
            let skipped = if same { vec![] } else { nameless_rows(&lines) };
            let mut nameless = skipped.len();
            let mut found = look(&lines, nameless);
            let first = started.elapsed().as_millis();
            if let (Some(p), true, true) = (&found.panel, pressed, !skipped.is_empty()) {
                if !(shown && last_panel.as_ref().is_some_and(|l| l.2 == *p)) {
                    out(ScanOut::Panel(p.clone()));
                    shown = true;
                }
                for at in skipped.iter().take(4) {
                    let named: Vec<Line> = picture.part(*at, 1.35).into_iter().filter(|l| !embark_ids(std::slice::from_ref(&l.text)).is_empty()).collect();
                    if !named.is_empty() {
                        lines.extend(named);
                        nameless -= 1;
                    }
                }
                lines.sort_by(|a, b| a.y.total_cmp(&b.y));
                found = look(&lines, nameless);
            }
            let fresh = texts(&lines);
            // the names stood somewhere else than last time: the map has to show that place, or the next look could not be compared
            let letters = if letters.names == *NAMES.lock().unwrap() { letters } else { picture.letters() };
            last_read = found.panel.is_some().then(|| (letters, lines));
            // the last reading's text, only on this computer, replaced every time: shows exactly what was read
            if !same {
                let _ = std::fs::write(crate::settings::data_dir().join("lobby-ranks-last.txt"), format!("{title}\n{}", fresh.join("\n")));
                let heading = if title.is_empty() { String::new() } else { format!(", title \"{}\"", title.chars().filter(|c| !c.is_control()).take(40).collect::<String>()) };
                crate::log::log(format!("lobby ranks: {how}, {}{heading}; {} rows without a name, {nameless} still; {first} ms, in all {} ms", found.log, skipped.len(), started.elapsed().as_millis()));
            }
            match found.panel {
                Some(panel) => {
                    tries = 5; // done for this press
                    blind = 0;
                    // somebody from the last reading is not in this one: everything once more, to be sure he left
                    let missing = !same && nameless == 0 && somebody_missing(&fresh, before.last());
                    whole = missing;
                    again = Some(Instant::now() + if missing { Duration::from_millis(350) } else { LOOK });
                    // nothing new: nothing to draw
                    if pressed && !(shown && last_panel.as_ref().is_some_and(|l| l.2 == panel)) {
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
                    blind += u32::from(more);
                    if more && blind < 2 {
                        again = Some(Instant::now() + Duration::from_millis(350));
                    } else if (tries >= 2 || more) && shown {
                        shown = false;
                        last_panel = None;
                        out(ScanOut::PanelHide);
                        crate::log::log("lobby ranks: not in a match, the last panel is hidden");
                        if more {
                            tries = 5;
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
#[allow(clippy::too_many_arguments)]
fn reading(lines: &[String], title: Option<Mode>, earlier: &[Vec<String>], most: usize, b: &Board, st: &HashMap<String, (Instant, Arc<Board>)>, me: &str, lobby_board: &str, lobby_best: bool, last_change: Option<&str>) -> Reading {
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
    // which mode: the setting, or (auto) what the title of the scoreboard says. Only when it can't be read: the board most players
    // here are on, a guess
    let auto = lobby_board.eq_ignore_ascii_case("auto");
    let most = most.max(scan.ids);
    let possible: Vec<BoardHits> = hits
        .iter()
        .filter(|h| if title == Some(Mode::Cup) { h.ranked || h.label == "World Tour" } else { !too_many_for(&h.label, most) })
        .map(|h| BoardHits { label: h.label.clone(), ranked: h.ranked, unit: h.unit.clone(), players: h.players.clone() })
        .collect();
    let guess = match title {
        Some(Mode::Board(m)) => (hits.iter().find(|h| h.label.replace(' ', "").eq_ignore_ascii_case(&m.replace(' ', ""))).map_or(m.to_string(), |h| h.label.clone()), true),
        _ => auto_board(&possible, last_change.filter(|l| !too_many_for(l, most))),
    };
    let chosen = match lobby_board.to_lowercase().as_str() {
        "auto" => guess.0.clone(),
        "ranked" => "Ranked".to_string(),
        _ => lobby_board.to_string(),
    };
    let sure = !auto || guess.1;
    let read = auto && matches!(title, Some(Mode::Board(_)));
    let name = b.live.iter().find(|i| i.label() == chosen && i.season == b.info.season).map_or(chosen.clone(), crate::modes::shown);
    let players = lobby_panel(&hits, &chosen, lobby_best);
    let log = format!(
        "{} player IDs, own ID {}, {} ranked, {} on any board ({} boards), mode {chosen}{}",
        scan.ids,
        if scan.me_seen { "seen" } else { "not seen" },
        scan.players.len(),
        players.len(),
        hits.len(),
        if read { " (title)" } else if auto { " (guess)" } else { "" }
    );
    let panel = scan.is_scoreboard().then(|| {
        let how = if !auto {
            name.clone()
        } else if read {
            format!("{name}, as the scoreboard says")
        } else if sure {
            format!("{name}, the mode most of them are on")
        } else {
            format!("{name} is a guess: the title could not be read")
        };
        let note = if lobby_best {
            format!("Read {} players. {how}, or their best other mode. Only top 10,000 players show up.", scan.ids)
        } else {
            format!("Read {} players. {how} only. Only top 10,000 players show up.", scan.ids)
        };
        json!({"players": players, "read": scan.ids, "note": note,
            "title": format!("LOBBY: {}{}", name.to_uppercase(), if sure { "" } else { "?" }), "chosen": chosen,
            "empty": format!("Nobody on this scoreboard is in a top 10,000{}.", if lobby_best { "" } else { " of this mode" })})
    });
    Reading { panel, ids: scan.ids, log }
}

/// The part of the screen the scoreboard is in: without the outer edges. Wide, because a contract moves it to the side.
pub fn crop(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let (x0, y0) = (w / 40, h / 20);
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

/// The title and the scoreboard's rows (for trying it out from the command line)
pub fn read_screen() -> Result<Vec<String>, String> {
    Seen::take().map(|p| [vec![p.title()], texts(&p.lines())].concat())
}

/// One picture of the scoreboard, for everything one reading needs
struct Seen {
    /// the scoreboard: 4 bytes for each pixel, `w` x `h`
    px: Vec<u8>,
    w: usize,
    h: usize,
    /// the top of the screen with the title, as wide as the scoreboard
    top: Vec<u8>,
    /// the whole screen: width and height
    screen: (usize, usize),
}

impl Seen {
    fn take() -> Result<Seen, String> {
        let (px, screen) = screen_picture()?;
        Ok(Seen::cut(px, screen))
    }

    /// `px`: the middle of the screen like crop() says, but from the very top of the screen
    fn cut(mut px: Vec<u8>, screen: (usize, usize)) -> Seen {
        let (_, y0, cw, ch) = crop(screen.0 as i32, screen.1 as i32);
        let line = cw as usize * 4;
        let top = px[..((crate::title::TOP * screen.1 as f32) as usize + 1).min(px.len() / line) * line].to_vec();
        px.drain(..y0 as usize * line);
        Seen { px, w: cw as usize, h: ch as usize, top, screen }
    }

    fn title(&self) -> String {
        behind_the_game(|| crate::title::read(&self.top, self.w, crop(self.screen.0 as i32, self.screen.1 as i32).0 as usize, self.screen.0, self.screen.1))
    }

    fn lines(&self) -> Vec<Line> {
        behind_the_game(|| read_lines(&self.px, self.w, self.h, self.screen.1))
    }

    /// Only the rows between these heights, in the name column. `detail`: how much bigger than usual
    fn part(&self, (from, to): (f32, f32), detail: f32) -> Vec<Line> {
        let (y0, y1) = (from.max(0.0) as usize, (to.max(0.0) as usize).min(self.h));
        if y1 < y0 + 16 {
            return vec![];
        }
        let (l, r) = *NAMES.lock().unwrap();
        let px = &self.px[y0 * self.w * 4..y1 * self.w * 4];
        let words = behind_the_game(|| words_in(px, self.w, y1 - y0, self.screen.1, self.w * l / 1000, self.w * r / 1000, detail));
        lines_from_words(&words).into_iter().map(|x| Line { y: x.y + y0 as f32, ..x }).collect()
    }

    /// The white letters in the name column as a small map: only when these change it is worth reading again
    fn letters(&self) -> Letters {
        let (from, to) = *NAMES.lock().unwrap();
        let mut on = vec![];
        for line in self.px.chunks_exact(self.w * 4).step_by(3) {
            on.extend(line[self.w * from / 1000 * 4..self.w * to / 1000 * 4].chunks_exact(4).step_by(3).map(|p| match (p[0], p[1], p[2]) {
                (0, 0, 0) => HIDDEN,
                (a, b, c) => u8::from(a.min(b).min(c) > 180),
            }));
        }
        Letters { rows: self.h.div_ceil(3), on, names: (from, to) }
    }
}

/// In the map of letters: one of our own windows covers this place (they are painted black in the picture), so nobody knows
const HIDDEN: u8 = 2;

/// See Seen::letters
#[derive(Clone, PartialEq)]
struct Letters {
    rows: usize,
    on: Vec<u8>,
    names: (usize, usize),
}

impl Letters {
    /// Where the names are not the same any more: (top, bottom) in pixels. None: too much of it, or not comparable
    fn changed(&self, now: &Letters, row: f32) -> Option<Vec<(f32, f32)>> {
        if self.rows != now.rows || self.on.len() != now.on.len() || self.names != now.names || self.rows == 0 || self.on.iter().filter(|v| **v == 1).count() < 200 {
            return None;
        }
        let w = self.on.len() / self.rows;
        let mut out: Vec<(f32, f32)> = vec![];
        for (y, (a, b)) in self.on.chunks_exact(w).zip(now.on.chunks_exact(w)).enumerate() {
            // single dots come and go with what moves behind the scoreboard
            if a.iter().zip(b).filter(|(a, b)| a != b && **a != HIDDEN && **b != HIDDEN).count() < 4 {
                continue;
            }
            let (top, end) = (y as f32 * 3.0 - row, y as f32 * 3.0 + row);
            match out.last_mut() {
                Some(l) if top <= l.1 => l.1 = end,
                _ => out.push((top, end)),
            }
        }
        (out.iter().map(|(a, b)| b - a).sum::<f32>() < self.rows as f32 * 3.0 * 0.4).then_some(out)
    }
}

/// The last reading with the changed parts read again
fn patch(old: &[Line], parts: &[(f32, f32)], read: impl Fn((f32, f32)) -> Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = old.iter().filter(|l| !parts.iter().any(|(a, b)| l.y > *a && l.y < *b)).cloned().collect();
    for p in parts {
        // a row at the edge is only half in the picture: a little more is read, and only what has its middle inside counts
        let room = (p.1 - p.0) * 0.25;
        out.extend(read((p.0 - room, p.1 + room)).into_iter().filter(|l| l.y > p.0 && l.y < p.1));
    }
    out.sort_by(|a, b| a.y.total_cmp(&b.y));
    out
}

/// On a thread of its own that only runs when the game has nothing to do on that core
fn behind_the_game<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let job = s.spawn(|| {
            crate::system::step_back();
            work()
        });
        job.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

/// Where the names stood last time, in thousandths of the picture's width: usually left of the middle
static NAMES: Mutex<(usize, usize)> = Mutex::new(USUAL);
const USUAL: (usize, usize) = (79, 500);

/// Only the part with the names is read. With a contract on the screen the whole scoreboard stands somewhere else, and that part ends
/// in the middle of the names: then the whole width is read in one piece, and the next time the right part at once.
#[cfg(test)]
pub fn read_board(px: &[u8], w: usize, h: usize, screen: usize) -> Vec<String> {
    texts(&read_lines(px, w, h, screen))
}

fn read_lines(px: &[u8], w: usize, h: usize, screen: usize) -> Vec<Line> {
    let (from, to) = *NAMES.lock().unwrap();
    let (from, to) = (w * from / 1000, w * to / 1000);
    let words = words_in(px, w, h, screen, from, to, 1.0);
    let rows = lines_from_words(&words);
    let found = embark_ids(&texts(&rows)).len();
    // a name that touches the edge is probably cut off there
    let edge = h as f32 * 0.012;
    let cut = words.iter().filter(|x| x.0 < edge || x.0 + x.2 > (to - from) as f32 - edge).count();
    if found >= 8 && cut < 2 {
        return rows;
    }
    let all = words_in(px, w, h, screen, 0, w, 1.0);
    let wide = lines_from_words(&all);
    if embark_ids(&texts(&wide)).len() < found.max(1) {
        return rows;
    }
    // the middle one of all words with a "#" is in the name column
    let mut at: Vec<f32> = all.iter().filter(|x| x.4.contains('#')).map(|x| x.0).collect();
    at.sort_by(f32::total_cmp);
    if at.len() >= 4 {
        let left = (at[at.len() / 2] / w as f32 * 1000.0) as usize;
        *NAMES.lock().unwrap() = if (USUAL.0 + 90..USUAL.1 - 170).contains(&left) { USUAL } else { (left.saturating_sub(150), (left + 230).min(1000)) };
    }
    wide
}

/// The words in the columns `from` to `to` of the picture, with our own reader (reader.rs)
fn words_in(px: &[u8], w: usize, h: usize, screen: usize, from: usize, to: usize, detail: f32) -> Vec<crate::reader::Word> {
    let part: Vec<u8> = px.chunks_exact(w * 4).flat_map(|line| &line[from * 4..to * 4]).copied().collect();
    crate::reader::Reader::get().words(&part, to - from, h, screen as f32 / detail)
}

/// The middle of the screen like crop() says, but from the very top (the title stands there), and the size of the whole screen
#[cfg(windows)]
fn screen_picture() -> Result<(Vec<u8>, (usize, usize)), String> {
    let (sw, sh) = screen_size();
    let (x0, y0, cw, ch) = crop(sw, sh);
    if cw <= 0 || ch <= 0 {
        return Err("No screen found".into());
    }
    let px = grab(x0, 0, cw, y0 + ch)?;
    if px.chunks_exact(4).step_by(97).all(|p| p[0] < 8 && p[1] < 8 && p[2] < 8) {
        return Err("The screen picture was black. Set THE FINALS to Windowed Fullscreen".into());
    }
    Ok((px, (sw as usize, sh as usize)))
}

#[cfg(target_os = "linux")]
fn grab_kwin() -> Result<(Vec<u8>, (usize, usize)), String> {
    // one connection for all pictures
    static BUS: std::sync::OnceLock<zbus::blocking::Connection> = std::sync::OnceLock::new();
    use std::io::Read as _;
    use zbus::zvariant::{Fd, OwnedValue, Value};
    let err = |e: zbus::Error| e.to_string();
    let conn = match BUS.get() {
        Some(c) => c,
        None => {
            let c = zbus::blocking::Connection::session().map_err(err)?;
            BUS.get_or_init(|| c)
        }
    };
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
    if w < 40 || h < 40 || stride < w * 4 || raw.len() < stride * (h - 1) + w * 4 {
        return Err("the picture is incomplete".into());
    }
    // only the part that is needed
    let (x0, y0, cw, ch) = crop(w as i32, h as i32);
    Ok((bgra(&raw[x0 as usize * 4..], cw as usize, (y0 + ch) as usize, stride, format)?, (w, h)))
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
    let mut out = vec![255u8; w * h * 4];
    for (line, to) in raw.chunks(stride).zip(out.chunks_exact_mut(w * 4)) {
        for (c, t) in line[..w * 4].chunks_exact(4).zip(to.chunks_exact_mut(4)) {
            (t[0], t[1], t[2]) = if swap { (c[2], c[1], c[0]) } else { (c[0], c[1], c[2]) };
        }
    }
    Ok(out)
}

/// The same on Linux
#[cfg(target_os = "linux")]
fn screen_picture() -> Result<(Vec<u8>, (usize, usize)), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // only the game's own window, so our pop-ups are never in it
        return grab_kwin().map_err(|e| {
            crate::log::log(format!("lobby ranks: no picture from KWin: {e}"));
            "Lobby ranks can't read the screen on this desktop (it works on KDE Plasma and X11)".to_string()
        });
    }
    let (c, screen) = crate::system::x11_conn().ok_or("The scoreboard reader needs X11 or KDE Plasma")?;
    let root = &c.setup().roots[*screen];
    let (sw, sh) = (root.width_in_pixels as i32, root.height_in_pixels as i32);
    let (x0, y0, cw, ch) = crop(sw, sh);
    let ch = y0 + ch;
    let img = c
        .get_image(ImageFormat::Z_PIXMAP, root.root, x0 as i16, 0, cw as u16, ch as u16, !0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    if img.data.len() < (cw * ch * 4) as usize {
        return Err("Unexpected screen format".into());
    }
    let mut data = img.data;
    mask_own_windows(&mut data, cw, ch, x0, 0);
    Ok((data, (sw as usize, sh as usize)))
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
        let ids: Vec<String> = (0..12).map(|i| format!("PLAYER{}#{:04}", (b'A' + i) as char, 1000 + i as u32 * 7)).collect();
        let on = |n: usize| Board { rows: ids.iter().take(n).enumerate().map(|(i, id)| row(i as u32 + 1, id, "", 1)).collect(), ..Default::default() };
        let mut ranked = on(0);
        ranked.info.season = 98; // no season of the built-in list of modes
        let b = |slug: &str, name: &str| embark::BoardInfo { slug: slug.into(), name: name.into(), season: 98, ..Default::default() };
        ranked.live = vec![b("s98ps", "PowerShift"), b("s98bo", "Blast Off")];
        let st: HashMap<String, (Instant, Arc<Board>)> = HashMap::from([("s98ps".into(), (Instant::now(), Arc::new(on(6)))), ("s98bo".into(), (Instant::now(), Arc::new(on(3))))]);
        assert_eq!(reading(&ids, None, &[], 0, &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "Blast Off");
        assert_eq!(reading(&ids[..10], None, &[], 0, &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "PowerShift");
        // this reading missed two, an earlier one of the match had all twelve
        assert_eq!(reading(&ids[..10], None, &[ids.clone()], 12, &ranked, &st, "", "auto", true, None).panel.unwrap()["chosen"], "Blast Off");
    }
    #[test]
    fn a_club_tag_with_a_misread_bracket() {
        // how the reader wrote real rows on 2026-12-29 (other names in place of other players')
        let me = "TTVKianFloppaYT#3972";
        for row in ["M_[FLOPPTTVKIANFLOPPAYT#3972 P O O 1 O oo 234", "[3 [FLOPPTTVKIANFLOPPAYT#3972P 8 4 6 O oo", "M [/ 28,101[ELOPR] TTVKIANFLOPPAYT#3972#49 O O",
            "M [ 24,942[LOPR] TTVKIANFLOPPAYT#3972 O O O", "M [ELoPP TTVKIANFLOPPAYT#3972,P", "M FLOPP] TTVKIANFLOPPAYT#3972", "L 25,285TTVKIANFLOPPAYT#3972#<39 O O"] {
            assert!(match_lines(&[row.to_string()], &[], me).me_seen, "{row}");
        }
        // the score in front takes no digits away from a name that begins with one
        assert!(match_lines(&["L 25,28544CATS#0370 O".to_string()], &[], "44Cats#0370").me_seen);
        assert!(!match_lines(&["M [FLOPPTTVKIANFLOPPAYT#3973 P".to_string()], &[], me).me_seen);
    }
    #[test]
    fn who_left_is_gone_with_the_second_reading() {
        let all: Vec<String> = (0..12).map(|i| format!("PLAYER{}#{:04}", (b'A' + i) as char, 1000 + i as u32 * 7)).collect();
        let without: Vec<String> = all.iter().skip(1).cloned().collect();
        let b = Board { rows: all.iter().enumerate().map(|(i, id)| row(i as u32 + 1, id, "", 1)).collect(), ..Default::default() };
        let shown = |now: &[String], earlier: &[Vec<String>], nameless| {
            reading(now, None, still_count(earlier, nameless), 12, &b, &HashMap::new(), "", "ranked", false, None).panel.unwrap()["players"].as_array().unwrap().len()
        };
        // missing once: maybe only not read, so he stays and it looks again
        assert_eq!(shown(&without, std::slice::from_ref(&all), 0), 12);
        assert!(somebody_missing(&without, Some(&all)) && !somebody_missing(&all, Some(&without)) && !somebody_missing(&all, None));
        // missing twice, with a name in every row: he left
        assert_eq!(shown(&without, &[all.clone(), without.clone()], 0), 11);
        // a row without a name: that may be him
        assert_eq!(shown(&without, &[all.clone(), without.clone()], 1), 12);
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
    fn only_changed_rows_are_read_again() {
        // a small map: 200 lines of 100 dots, a name every 10 lines
        let map = |without: Option<usize>| Letters { rows: 200, names: USUAL, on: (0..200 * 100).map(|i| u8::from((i / 100) % 10 < 4 && i % 3 == 0 && Some(i / 1000) != without)).collect() };
        let all = map(None);
        assert_eq!(all.changed(&all, 20.0), Some(vec![]));
        // the fifth name is gone: only its place (lines 50 to 53, three pixels each)
        assert_eq!(all.changed(&map(Some(5)), 20.0), Some(vec![(130.0, 179.0)]));
        // dots that come and go are no change; another size, or nothing there, can't be compared
        let mut dot = all.clone();
        dot.on[150] ^= 1;
        assert_eq!(all.changed(&dot, 20.0), Some(vec![]));
        assert_eq!(all.changed(&Letters { rows: 199, ..all.clone() }, 20.0), None);
        // the panel opens over some names: hidden is not gone
        let mut under = all.clone();
        under.on[5000..9000].fill(HIDDEN);
        assert_eq!(all.changed(&under, 20.0), Some(vec![]));
        let none = Letters { on: vec![0; 20000], ..all.clone() };
        assert_eq!(none.changed(&none, 20.0), None);
        assert_eq!(all.changed(&none, 20.0), None);
        let line = |y: f32, t: &str| Line { y, h: 20.0, text: t.into() };
        let old = [line(50.0, "A#1111"), line(150.0, "B#2222"), line(250.0, "C#3333")];
        let new = patch(&old, &[(130.0, 179.0)], |_| vec![line(120.0, "half"), line(151.0, "D#4444")]);
        assert_eq!(texts(&new), ["A#1111", "D#4444", "C#3333"]);
    }

    #[test]
    fn the_next_match_starts_empty() {
        let lobby = |from: u32| (0..10).map(|i| format!("PLAYER{}#{:04}", (b'A' + i as u8) as char, from + i * 7)).collect::<Vec<_>>();
        let (a, mut b) = (lobby(1000), lobby(5000));
        assert!(other_lobby(&b, &a) && !other_lobby(&a, &a) && !other_lobby(&b[..4], &a));
        b[0] = a[0].clone(); // you are in both
        assert!(other_lobby(&b, &a));
        // half of the lobby left and others came: still the same match
        assert!(!other_lobby(&[&a[..5], &b[5..]].concat(), &a));
    }

    #[test]
    fn a_tag_stuck_to_the_name() {
        // real misreadings, 2027-01-01 (made-up players)
        let rows = vec![row(1, "Totochic#0290", "", 1), row(2, "Daeltam#1169", "", 1), row(3, "Vlad#4014", "", 1), row(4, "Tam#1169", "", 1)];
        for (line, name) in [("M [gTOTOCHIC#0290 P 10 2 2", "Totochic#0290"), ("H Dg9DAELTAM#1169 P", "Daeltam#1169"), ("H EaavLAD#4014 9 1 9 O", "Vlad#4014")] {
            let found = match_lines(&[line.to_string()], &rows, "");
            assert_eq!(found.players.iter().map(|p| p["name"].as_str().unwrap()).collect::<Vec<_>>(), [name], "{line}");
        }
        // another number, or another name with the same number: nobody
        assert!(match_lines(&["M XTOTOCHIC#0291".to_string(), "M TOTOCHICX#0290".to_string()], &rows, "").players.is_empty());
    }

    #[test]
    fn the_title_decides() {
        let ids: Vec<String> = (0..10).map(|i| format!("PLAYER{}#{:04}", (b'A' + i) as char, 1000 + i as u32 * 7)).collect();
        let on = |n: usize| Board { rows: ids.iter().take(n).enumerate().map(|(i, id)| row(i as u32 + 1, id, "", 1)).collect(), ..Default::default() };
        let mut ranked = on(9);
        ranked.info = embark::BoardInfo { slug: "s99".into(), name: "Season 99".into(), kind: 1, season: 99 };
        let b = |slug: &str, name: &str, kind| embark::BoardInfo { slug: slug.into(), name: name.into(), season: 99, kind };
        ranked.live = vec![b("s99tdm", "Team Deathmatch", 14), b("s99wt", "World Tour", 9)];
        let st: HashMap<String, (Instant, Arc<Board>)> = HashMap::from([("s99tdm".into(), (Instant::now(), Arc::new(on(1)))), ("s99wt".into(), (Instant::now(), Arc::new(on(4))))]);
        let chosen = |title| reading(&ids, title, &[], 0, &ranked, &st, "", "auto", true, Some("World Tour")).panel.unwrap();
        // nine are on Ranked and only one on Team Deathmatch: the title knows better
        assert_eq!(chosen(Some(Mode::Board("Team Deathmatch")))["title"], "LOBBY: TEAM DEATHMATCH");
        assert_eq!(chosen(Some(Mode::Cup))["chosen"], "Ranked");
        assert_eq!(chosen(None)["chosen"], "Ranked");
    }

    /// Everything on real screens: BENCH=folder cargo test --release bench_all -- --ignored --nocapture (see README.md here)
    /// Stops with an error when it finds fewer players or modes than best.txt in that folder says.
    #[test]
    #[ignore]
    fn bench_all() {
        let dir = std::path::PathBuf::from(std::env::var("BENCH").unwrap());
        let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("truth.json")).unwrap()).unwrap();
        let (mut hit, mut all, mut wrong, mut modes, mut again) = (0, 0, 0, 0, 0);
        let (mut t_all, mut t_title, mut t_part, mut t_look) = (0.0, 0.0, 0.0, 0.0);
        let shots: Vec<(Seen, Vec<String>, String)> = json.as_array().unwrap().iter().map(|s| {
            let raw = std::fs::read(dir.join(s["file"].as_str().unwrap())).unwrap();
            let head: Vec<&[u8]> = raw.splitn(4, |b| *b == b'\n').collect();
            let size: Vec<usize> = String::from_utf8_lossy(head[1]).split(' ').map(|x| x.parse().unwrap()).collect();
            let (x0, y0, cw, ch) = crop(size[0] as i32, size[1] as i32);
            let px = head[3].chunks_exact(size[0] * 3).take((y0 + ch) as usize).flat_map(|l| l[x0 as usize * 3..][..cw as usize * 3].chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255])).collect();
            (Seen::cut(px, (size[0], size[1])), s["players"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect(), s["mode"].as_str().unwrap().to_string())
        }).collect();
        // everybody from every screen is on the board: a name must be found on its own screen and nowhere else
        let mut names: Vec<String> = shots.iter().flat_map(|s| s.1.clone()).collect();
        names.sort();
        names.dedup();
        let board: Vec<Row> = names.iter().enumerate().map(|(i, n)| row(i as u32 + 1, n, "", 1)).collect();
        let who = |lines: &[Line]| -> Vec<String> { match_lines(&texts(lines), &board, "").players.iter().map(|p| p["name"].as_str().unwrap().to_string()).collect() };
        for (k, (s, players, want)) in shots.iter().enumerate() {
            let t = Instant::now();
            let title = s.title();
            t_title += t.elapsed().as_secs_f64();
            let ok = crate::title::mode(&title) == Some(Mode::Board(match want.as_str() { "Ranked" => "Ranked", "Blast Off" => "Blast Off", _ => "Team Deathmatch" }));
            modes += usize::from(ok);
            let t = Instant::now();
            let mut lines = s.lines();
            for at in nameless_rows(&lines).into_iter().take(4) {
                lines.extend(s.part(at, 1.35));
            }
            t_all += t.elapsed().as_secs_f64();
            let got = who(&lines);
            hit += players.iter().filter(|p| got.contains(p)).count();
            wrong += got.iter().filter(|p| !players.contains(p)).count();
            all += players.len();
            println!("{k}: {} of {}, mode {}", got.len(), players.len(), if ok { "right" } else { &title });
            for p in players.iter().filter(|p| !got.contains(p)) { println!("   missed {p}") }
            // somebody leaves: a row in the middle goes dark; only that part is read again
            let with: Vec<&Line> = lines.iter().filter(|l| !embark_ids(std::slice::from_ref(&l.text)).is_empty()).collect();
            let Some(gone) = with.get(with.len() / 2) else { continue };
            let mut px = s.px.clone();
            for y in (gone.y - 0.7 * gone.h) as usize..(gone.y + 0.7 * gone.h) as usize {
                px[y * s.w * 4..(y + 1) * s.w * 4].fill(40);
            }
            let less = Seen { px, top: s.top.clone(), ..*s };
            let t = Instant::now();
            let (a, b) = (s.letters(), less.letters());
            t_look += t.elapsed().as_secs_f64() / 2.0;
            let Some(parts) = a.changed(&b, s.screen.1 as f32 * 0.016) else { println!("   not comparable"); continue };
            let t = Instant::now();
            let now = patch(&lines, &parts, |p| less.part(p, 1.0));
            t_part += t.elapsed().as_secs_f64();
            let left = who(&now);
            let should: Vec<String> = got.iter().filter(|p| !who(std::slice::from_ref(*gone)).contains(p)).cloned().collect();
            again += usize::from(left == should);
            if left != should { println!("   after one left: {left:?} instead of {should:?}") }
        }
        let n = shots.len();
        let ms = |t: f64| (t / n as f64 * 1000.0).round();
        println!("players {hit} of {all}, wrong {wrong}, modes {modes} of {n}, one left {again} of {n}\nall {} ms, title {} ms, a changed row {} ms, a look without a change {} ms", ms(t_all), ms(t_title), ms(t_part), ms(t_look));
        if let Ok(best) = std::fs::read_to_string(dir.join("best.txt")) {
            let b: Vec<usize> = best.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            assert!(hit >= b[0] && wrong <= b[1] && modes >= b[2] && again >= b[3], "worse than the best version so far: {best}");
        }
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
}

