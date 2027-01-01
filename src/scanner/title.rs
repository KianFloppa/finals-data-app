//! Which mode is played: the game writes it in big letters at the top left of every scoreboard ("TEAM DEATHMATCH").
//! Until 1.16 the top of the screen was cut off before reading, right through that line, so the app had to guess the mode
//! from the leaderboards the players are on. Now the line is cut out on its own, set upright (it is slanted) and read.

use crate::reader::Reader;

/// What the title says
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// A mode with its own leaderboard, by Embark's name for that board
    Board(&'static str),
    /// A round of a tournament ("KNOCKOUT ROUND 1"), but not which one: Ranked or Cashout
    Cup,
}

/// How slanted the title is
const SLANT: f32 = 0.222; // 12.5 degrees
/// How much of the screen, from the top, the title needs
pub const TOP: f32 = 0.104;

/// The text of the title. `px`: the top of the screen, 4 bytes for each pixel (blue, green, red, unused), `w` wide, starting
/// `x0` pixels from the left edge of a screen of `screen_w` x `screen_h`. Empty when nothing is there.
pub fn read(px: &[u8], w: usize, x0: usize, screen_w: usize, screen_h: usize) -> String {
    // on wider screens the game keeps its menus in a 16:9 part in the middle
    let hud = (screen_h as f32 * 16.0 / 9.0).min(screen_w as f32);
    let left = (screen_w as f32 - hud) / 2.0 + 0.0625 * hud - x0 as f32;
    let (sw, sh) = ((0.39 * hud) as usize, (TOP * screen_h as f32) as usize);
    if sw < 16 || sh < 16 || px.len() < w * sh * 4 {
        return String::new();
    }
    let mut up = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        let shift = (sh - y) as f32 * SLANT + left;
        for x in 0..sw {
            let from = (x as f32 + shift).max(0.0) as usize;
            if from < w {
                let (a, b) = ((y * sw + x) * 4, (y * w + from) * 4);
                up[a..a + 4].copy_from_slice(&px[b..b + 4]);
            }
        }
    }
    let words = Reader::get().words(&up, sw, sh, screen_h as f32 * 1.25);
    words.into_iter().map(|w| w.4).collect::<Vec<_>>().join(" ")
}

/// Only letters, and the ones that look alike as one: "$" and "5" are an S
fn plain(s: &str) -> Vec<char> {
    s.to_uppercase()
        .chars()
        .filter_map(|c| match c {
            '0' => Some('O'),
            '1' | '|' | '!' => Some('I'),
            '5' | '$' => Some('S'),
            '8' => Some('B'),
            '2' => Some('Z'),
            c if c.is_ascii_alphabetic() => Some(c),
            _ => None,
        })
        .collect()
}

/// How many letters are wrong in the best place of `text` for `word`
fn wrong(text: &[char], word: &[char]) -> usize {
    let mut prev: Vec<usize> = vec![0; text.len() + 1];
    for (i, a) in word.iter().enumerate() {
        let mut cur = vec![i + 1; text.len() + 1];
        for (j, b) in text.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(a != b)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev.into_iter().min().unwrap_or(word.len())
}

/// The mode a title means. One wrong letter in five is fine, so a small misreading never turns one mode into another.
pub fn mode(text: &str) -> Option<Mode> {
    let t = plain(text);
    let has = |w: &str| {
        let w = plain(w);
        wrong(&t, &w) * 5 <= w.len()
    };
    // the long names first: "RANKED CASHOUT" also has "CASHOUT" in it
    for (w, m) in [
        ("TEAM DEATHMATCH", "Team Deathmatch"), ("RANKED CASHOUT", "Ranked"), ("JINGLE BLAST", "Blast Off"), ("SOLO SHOWDOWN", "Solo Showdown"),
        ("POWER SHIFT", "PowerShift"), ("POINT BREAK", "Point Break"), ("QUICK CASH", "Quick Cash"), ("WORLD TOUR", "World Tour"), ("BLAST OFF", "Blast Off"),
        ("CASHOUT", "World Tour"),
    ] {
        if has(w) {
            return Some(Mode::Board(m));
        }
    }
    (has("KNOCKOUT ROUND") || has("FINAL ROUND")).then_some(Mode::Cup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_means_one_mode() {
        for (t, m) in [
            ("TEAMDEATHMMATCH", "Team Deathmatch"), ("TEAM DEATHMATCH 4R $1,2", "Team Deathmatch"), ("JIWNGLEBLAST $4,500", "Blast Off"),
            ("KNOCKOUT ROUND2 RANKEDCASHOUT SHOUT", "Ranked"), ("QUICK CASH", "Quick Cash"), ("P0WER SH1FT", "PowerShift"), ("POINT BREAK", "Point Break"),
            ("KNOCKOUT ROUND 1 CASHOUT", "World Tour"), ("VINNERS TEAM DEATHMATCH /SYS$HORIZON", "Team Deathmatch"),
        ] {
            assert_eq!(mode(t), Some(Mode::Board(m)), "{t}");
        }
        assert_eq!(mode("KNOCKOUT ROUND 1"), Some(Mode::Cup));
        // nothing, the score, half a title: no mode, never a wrong one
        for t in ["", "$1,200/3,000", "ILAMUEAIHMAILH", "LAMULAnMMAILn", "SCOREBOARD", "STANDARD ISSUE", "TEAM"] {
            assert_eq!(mode(t), None, "{t}");
        }
    }

    /// The real titles of 18 scoreboards (only the top left corner of the screen, no names): none may ever be read wrong again
    #[test]
    fn real_titles() {
        let raw = include_bytes!("../../tools/reader/titles.pgm");
        let head: Vec<&[u8]> = raw.splitn(4, |b| *b == b'\n').collect();
        let names: Vec<&str> = include_str!("../../tools/reader/titles.txt").lines().collect();
        let (w, h) = (600usize, 75usize); // of a screen with 1280 x 720
        assert!(names.len() >= 18 && head[3].len() == w * h * names.len());
        for (one, want) in head[3].chunks_exact(w * h).zip(names) {
            let px: Vec<u8> = one.iter().flat_map(|v| [*v, *v, *v, 255]).collect();
            let text = read(&px, w, 0, 1280, 720);
            assert_eq!(mode(&text), Some(Mode::Board(want)), "{text}");
        }
    }
}
