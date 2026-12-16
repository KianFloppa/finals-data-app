//! 1.3.0: server warnings and season end reminders.
//!
//! Server warnings (off by default): while THE FINALS runs, the app reads the public server status page's numbers
//! (FINALS DATA's `/v1/ping/status`, the same numbers https://thefinals-data.pages.dev/servers/ shows) every 5 minutes
//! and shows a pop-up when a region the player picked turns "failing", and one when it is fine again.
//! Season reminders (on by default): a pop-up 7 days and 1 day before the season ends, with where the player stands.
//! The end date comes from the site's seasons.json; until Embark confirms it, the pop-up says it is an estimate.
//! Both only read public pages. Nothing here touches the game.

use serde_json::{Value, json};
use std::collections::HashSet;

/// One region's state from the status page, judged for the player's country if that has enough tests, else for all.
pub fn region_states(mine: &Value, all: &Value) -> Vec<(String, String, String)> {
    let list = |v: &Value| v["regions"].as_array().cloned().unwrap_or_default();
    let global = list(all);
    list(mine)
        .iter()
        .map(|r| {
            let id = r["id"].as_str().unwrap_or("").to_string();
            let name = r["name"].as_str().unwrap_or(&id).to_string();
            let mut state = r["state"].as_str().unwrap_or("none").to_string();
            if state == "none" || state == "few" {
                if let Some(g) = global.iter().find(|g| g["id"] == r["id"]) {
                    state = g["state"].as_str().unwrap_or("none").to_string();
                }
            }
            (id, name, state)
        })
        .collect()
}

/// Pop-ups for the picked regions that started or stopped failing since the last look. Pure, so it is unit tested.
pub fn server_toasts(states: &[(String, String, String)], picked: &[String], failing: &mut HashSet<String>) -> Vec<Value> {
    let mut out = vec![];
    for (id, name, state) in states.iter().filter(|(id, _, _)| picked.contains(id)) {
        let was = failing.contains(id);
        if state == "failing" && !was {
            failing.insert(id.clone());
            out.push(json!({"cls":"down","kicker":"SERVER WARNING","big":"","side":name,
                "lines":[format!("Many players can't reach {name} right now (FINALS DATA server status)")],"league":"","sound":""}));
        } else if was && (state == "normal" || state == "slow") {
            failing.remove(id);
            out.push(json!({"cls":"up","kicker":"SERVER STATUS","big":"","side":name,
                "lines":[format!("{name} answers normally again")],"league":"","sound":""}));
        }
    }
    out
}

/// Days from `now` (seconds) until the season's end date (the start of that day, UTC), rounded up.
pub fn days_left(end: &str, now: u64) -> Option<i64> {
    let mut p = end.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    // days since 1970-01-01 (civil calendar)
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let end_s = (era * 146_097 + doe - 719_468) * 86_400;
    let left = end_s - now as i64;
    if left <= 0 { None } else { Some((left + 86_399) / 86_400) }
}

/// The reminder due now, if any: (key to remember, pop-up). `standing` is (league name, score, Ruby cut-off) on the
/// live ranked board. Pure, so it is unit tested.
pub fn season_toast(seasons: &Value, now: u64, reminded: &[String], standing: Option<(String, i64, Option<i64>)>) -> Option<(String, Value)> {
    let live = seasons["seasons"].as_array()?.iter().find(|s| s["live"] == true)?;
    let n = live["n"].as_i64()?;
    let days = days_left(live["end"].as_str()?, now)?;
    let which = if days <= 1 { 1 } else if days <= 7 { 7 } else { return None };
    let key = format!("s{n}-{which}");
    if reminded.contains(&key) {
        return None;
    }
    let sure = live["endConfirmed"] == true;
    let when = if days <= 1 { "in less than a day".to_string() } else { format!("in about {days} days") };
    let mut lines = vec![if sure {
        format!("Season {n} ends {when}")
    } else {
        format!("Season {n} ends {when} (estimate, Embark has not announced it)")
    }];
    if let Some((league, score, cut)) = standing {
        if league == "Ruby" {
            lines.push("You are Ruby. Hold your spot in the top 500".into());
        } else if let Some(c) = cut.filter(|c| *c > score) {
            lines.push(format!("You are {league}, {} RS below today's Ruby cut-off", crate::watch::num(c - score)));
        } else {
            lines.push(format!("You are {league}, {} RS", crate::watch::num(score)));
        }
    }
    Some((key, json!({"cls":"info","kicker":"SEASON END","big":"","side":format!("Season {n}"),"lines":lines,"league":"","sound":""})))
}

/// Reminders already shown (kept in reminded.json next to the settings, so a restart doesn't show them again).
pub fn load_reminded() -> Vec<String> {
    std::fs::read_to_string(crate::settings::config_dir().join("reminded.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_reminded(list: &[String]) {
    let dir = crate::settings::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let keep: Vec<&String> = list.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
    if let Ok(s) = serde_json::to_string(&keep) {
        let _ = std::fs::write(dir.join("reminded.json"), s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: &str) -> Vec<(String, String, String)> {
        vec![("europe-west1".into(), "Belgium".into(), state.into()), ("us-central1".into(), "Iowa".into(), "failing".into())]
    }

    #[test]
    fn warns_once_then_says_it_is_back() {
        let picked = vec!["europe-west1".to_string()];
        let mut f = HashSet::new();
        assert!(server_toasts(&st("normal"), &picked, &mut f).is_empty());
        let a = server_toasts(&st("failing"), &picked, &mut f);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0]["kicker"], "SERVER WARNING");
        assert!(server_toasts(&st("failing"), &picked, &mut f).is_empty(), "no repeat");
        assert!(server_toasts(&st("few"), &picked, &mut f).is_empty(), "unknown is not back");
        let b = server_toasts(&st("normal"), &picked, &mut f);
        assert_eq!(b[0]["kicker"], "SERVER STATUS");
    }

    #[test]
    fn country_falls_back_to_everyone() {
        let mine = json!({"regions":[{"id":"a","name":"A","state":"few"},{"id":"b","name":"B","state":"normal"}]});
        let all = json!({"regions":[{"id":"a","name":"A","state":"failing"},{"id":"b","name":"B","state":"failing"}]});
        let r = region_states(&mine, &all);
        assert_eq!(r[0].2, "failing");
        assert_eq!(r[1].2, "normal");
    }

    #[test]
    fn days_and_reminders() {
        // 2027-02-04 00:00 UTC = 1801958400
        assert_eq!(days_left("2027-02-04", 1_801_699_200 - 3 * 86_400), Some(3));
        assert_eq!(days_left("2027-02-04", 1_801_699_200 + 5), None);
        let s = json!({"seasons":[{"n":12,"end":"2027-02-04","live":true,"endConfirmed":false}]});
        let now = 1_801_699_200 - 6 * 86_400 - 100;
        let (k, t) = season_toast(&s, now, &[], Some(("Diamond 1".into(), 52_765, Some(53_221)))).unwrap();
        assert_eq!(k, "s12-7");
        assert!(t["lines"][0].as_str().unwrap().contains("estimate"));
        assert!(t["lines"][1].as_str().unwrap().contains("456 RS below"));
        assert!(season_toast(&s, now, &[k], None).is_none(), "shown once");
        assert!(season_toast(&s, 1_801_699_200 - 20 * 86_400, &[], None).is_none(), "too early");
        let (k1, _) = season_toast(&s, 1_801_699_200 - 3600, &["s12-7".into()], None).unwrap();
        assert_eq!(k1, "s12-1");
    }
}
