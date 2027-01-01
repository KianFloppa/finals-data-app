//! Which modes can be played right now and what they are called, from the site's list (data/modes.json). So a mode that left the
//! game (Solo Showdown) or an event that is over (Jingle Blast) is never guessed, and the app needs no update for it.

use crate::embark::BoardInfo;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

type List = HashMap<String, (bool, String)>;
static LIST: Mutex<(Option<Instant>, Option<List>)> = Mutex::new((None, None));

/// Once in six hours, after a failed try again in ten minutes. Call it where waiting for the internet is fine.
pub fn refresh() {
    let wait = {
        let l = LIST.lock().unwrap();
        l.0.is_some_and(|t| t.elapsed() < Duration::from_secs(if l.1.is_some() { 6 * 3600 } else { 600 }))
    };
    if wait {
        return;
    }
    let got = crate::net::get_text_within(&format!("{}/data/modes.json", crate::site()), Duration::from_secs(8)).ok().and_then(|t| parse(&t, &day(crate::watch::now_s())));
    let mut l = LIST.lock().unwrap();
    l.0 = Some(Instant::now());
    if got.is_some() {
        l.1 = got;
    }
}

/// Seconds since 1970 -> "2027-01-01"
fn day(s: u64) -> String {
    let z = (s / 86400) as i64 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}", yoe + era * 400 + i64::from(m <= 2))
}

fn parse(text: &str, today: &str) -> Option<List> {
    let v: Value = serde_json::from_str(text).ok()?;
    let out: List = v["modes"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            let on = match m["status"].as_str()? {
                "active" => true,
                "event" => m["from"].as_str().is_some_and(|d| d <= today) && m["to"].as_str().is_some_and(|d| today <= d),
                _ => false,
            };
            Some((m["board"].as_str()?.to_string(), (on, m["shown"].as_str().unwrap_or("").to_string())))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// A board whose mode is in the game today. One the list does not know (a new season or mode) counts as playable.
pub fn playable(slug: &str) -> bool {
    match &LIST.lock().unwrap().1 {
        Some(l) => l.get(slug).is_none_or(|x| x.0),
        None => !matches!(slug, "s12bo" | "s12ss"), // until the list is here: what was over when this version came out
    }
}

/// The name to show: the event's ("Jingle Blast") instead of Embark's name for the board ("Blast Off")
pub fn shown(b: &BoardInfo) -> String {
    let l = LIST.lock().unwrap();
    match l.1.as_ref().and_then(|l| l.get(&b.slug)) {
        Some((_, n)) if !n.is_empty() => n.clone(),
        None if b.slug == "s12bo" => "Jingle Blast".into(),
        _ => b.label(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_played() {
        assert_eq!(day(1_798_761_600), "2027-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        let t = r#"{"modes":[{"board":"s12tdm","status":"active"},{"board":"s12ss","status":"retired"},{"board":null,"status":"active"},
            {"board":"s12bo","status":"event","from":"2026-12-10","to":"2026-12-24","shown":"Jingle Blast"}]}"#;
        let on = |d: &str, s: &str| parse(t, d).unwrap()[s].0;
        assert!(on("2027-01-01", "s12tdm") && !on("2027-01-01", "s12ss") && !on("2027-01-01", "s12bo") && on("2026-12-24", "s12bo") && !on("2026-12-09", "s12bo"));
        assert!(parse("<html>", "2027-01-01").is_none() && parse(r#"{"modes":[]}"#, "2027-01-01").is_none());
    }
}
