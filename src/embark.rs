//! Reads THE FINALS leaderboards straight from Embark (the same pages the site's Worker reads):
//! https://id.embark.games/the-finals/leaderboards/<slug> carries the whole board (up to 10,000 rows)
//! inside <script id="__NEXT_DATA__">. Embark refreshes a board about every 15 minutes
//! (`lastUpdatedAt`), so the app reads it right after the next refresh is due instead of polling blindly.

use serde_json::Value;

pub const BASE: &str = "https://id.embark.games/the-finals/leaderboards/";

pub const LEAGUES: &[&str] = &[
    "Unranked", "Bronze 4", "Bronze 3", "Bronze 2", "Bronze 1", "Silver 4", "Silver 3", "Silver 2", "Silver 1",
    "Gold 4", "Gold 3", "Gold 2", "Gold 1", "Platinum 4", "Platinum 3", "Platinum 2", "Platinum 1",
    "Diamond 4", "Diamond 3", "Diamond 2", "Diamond 1", "Ruby",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub rank: u32,
    pub name: String,
    pub league: Option<u32>,
    /// Rank score, points, cash, or fans on the sponsor board.
    pub score: i64,
    pub steam: String,
    pub psn: String,
    pub xbox: String,
    pub club: String,
    pub sponsor: String,
}

#[derive(Clone, Debug, Default)]
pub struct BoardInfo {
    pub slug: String,
    pub name: String,
    pub kind: u32,
    pub season: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Board {
    pub info: BoardInfo,
    /// What the score means, for the pop-up: "RS", "points", "cash", "fans".
    pub unit: String,
    /// Epoch milliseconds of Embark's last refresh.
    pub updated: u64,
    pub rows: Vec<Row>,
    /// Every board that is live right now (from the same page).
    pub live: Vec<BoardInfo>,
}

impl BoardInfo {
    pub fn ranked(&self) -> bool {
        self.kind == 1
    }
    /// Short name for the pop-up, like the site's labels.
    pub fn label(&self) -> String {
        if self.kind == 1 {
            "Ranked".into()
        } else {
            self.name.clone()
        }
    }
}

pub fn league_name(n: Option<u32>) -> String {
    n.and_then(|i| LEAGUES.get(i as usize)).map(|s| s.to_string()).unwrap_or_default()
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn info(v: &Value) -> BoardInfo {
    BoardInfo {
        slug: text(v.get("slug")),
        name: text(v.get("name")),
        kind: int(v.get("kind")) as u32,
        season: int(v.get("season")) as u32,
    }
}

/// Parses an Embark leaderboard page. Kept separate from the download so it can be tested offline.
pub fn parse(html: &str) -> Result<Board, String> {
    let start_tag = "<script id=\"__NEXT_DATA__\" type=\"application/json\">";
    let a = html.find(start_tag).ok_or("no board data in the page")? + start_tag.len();
    let b = html[a..].find("</script>").ok_or("board data not closed")? + a;
    let v: Value = serde_json::from_str(&html[a..b]).map_err(|e| e.to_string())?;
    let p = v.pointer("/props/pageProps").ok_or("no pageProps")?;
    let meta = p.get("metadata").ok_or("no metadata")?;
    let bi = info(meta);
    let cols: Vec<String> = meta
        .get("columns")
        .and_then(|c| c.as_array())
        .map(|a| a.iter().map(|c| text(c.get("type")).to_lowercase()).collect())
        .unwrap_or_default();
    let fans = cols.iter().any(|c| c == "fans");
    let unit = if bi.kind == 1 {
        "RS".to_string()
    } else if fans {
        "fans".to_string()
    } else if cols.iter().any(|c| c == "cash") {
        "cash".to_string()
    } else {
        "points".to_string()
    };
    let rows = p
        .get("entries")
        .and_then(|e| e.as_array())
        .map(|a| {
            a.iter()
                .map(|r| Row {
                    rank: int(r.get("1")) as u32,
                    name: text(r.get("3")),
                    league: r.get("4").and_then(|l| l.as_u64()).map(|l| l as u32),
                    score: if fans { int(r.get("10")) } else { int(r.get("5")) },
                    steam: text(r.get("6")),
                    psn: text(r.get("7")),
                    xbox: text(r.get("8")),
                    club: text(r.get("12")),
                    sponsor: text(r.get("9")),
                })
                .filter(|r| r.rank > 0)
                .collect()
        })
        .unwrap_or_default();
    let live = p
        .get("leaderboards")
        .and_then(|l| l.as_array())
        .map(|a| a.iter().map(info).filter(|b| !b.slug.is_empty()).collect())
        .unwrap_or_default();
    Ok(Board { info: bi, unit, updated: int(p.get("lastUpdatedAt")).max(0) as u64, rows, live })
}

pub fn fetch(slug: &str) -> Result<Board, String> {
    if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("bad board name".into());
    }
    let html = crate::net::get_text(&format!("{BASE}{slug}"))?;
    parse(&html)
}

/// Finds a player on a board. Accepts the full Embark name (case does not matter), the name without
/// "#1234" when only one player has it, or an exact Steam, PlayStation or Xbox name.
pub fn find<'a>(rows: &'a [Row], who: &str) -> Option<&'a Row> {
    let w = who.trim().to_lowercase();
    if w.is_empty() {
        return None;
    }
    if let Some(r) = rows.iter().find(|r| r.name.to_lowercase() == w) {
        return Some(r);
    }
    if !w.contains('#') {
        let pre = format!("{w}#");
        let mut it = rows.iter().filter(|r| r.name.to_lowercase().starts_with(&pre));
        if let (Some(r), None) = (it.next(), it.next()) {
            return Some(r);
        }
    }
    let mut it = rows.iter().filter(|r| {
        [&r.steam, &r.psn, &r.xbox].iter().any(|n| !n.is_empty() && n.to_lowercase() == w)
    });
    match (it.next(), it.next()) {
        (Some(r), None) => Some(r),
        _ => None,
    }
}

/// How many players share a name typed without "#1234" (more than one means: ask which one).
pub fn count_same_name(rows: &[Row], who: &str) -> usize {
    let w = who.trim().to_lowercase();
    if w.is_empty() || w.contains('#') {
        return 0;
    }
    let pre = format!("{w}#");
    rows.iter().filter(|r| r.name.to_lowercase().starts_with(&pre)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(entries: &str, meta: &str) -> String {
        format!(
            r#"<html><script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"metadata":{meta},"entries":{entries},"leaderboards":[{{"slug":"s12","name":"Season 12","kind":1,"season":12}},{{"slug":"s12ps","name":"PowerShift","kind":12,"season":12}}],"lastUpdatedAt":1797231742936}}}}}}</script></html>"#
        )
    }
    const RANKED: &str = r#"{"id":"s12","name":"Season 12","slug":"s12","kind":1,"season":12,"columns":[{"type":"rank"},{"type":"league"}]}"#;

    #[test]
    fn parses_a_ranked_board() {
        let b = parse(&page(
            r#"[{"1":1,"2":"","3":"perzzonTTV#5485","4":21,"5":69902,"6":"perzzon","7":"","8":"","12":"NF"},{"1":2,"3":0,"5":"100"}]"#,
            RANKED,
        ))
        .unwrap();
        assert_eq!(b.info.slug, "s12");
        assert_eq!(b.unit, "RS");
        assert_eq!(b.updated, 1797231742936);
        assert_eq!(b.rows.len(), 2);
        assert_eq!(b.rows[0].name, "perzzonTTV#5485");
        assert_eq!(league_name(b.rows[0].league), "Ruby");
        assert_eq!(b.rows[1].name, "");
        assert_eq!(b.rows[1].score, 100);
        assert_eq!(b.live.len(), 2);
    }

    #[test]
    fn sponsor_board_uses_fans() {
        let meta = r#"{"slug":"s12s","name":"Sponsor","kind":7,"season":12,"columns":[{"type":"sponsor"},{"type":"fans"}]}"#;
        let b = parse(&page(r#"[{"1":1,"3":"Tex#1416","9":"ISEUL-T","10":1256670}]"#, meta)).unwrap();
        assert_eq!(b.unit, "fans");
        assert_eq!(b.rows[0].score, 1256670);
        assert_eq!(b.rows[0].sponsor, "ISEUL-T");
    }

    #[test]
    fn finds_players_many_ways() {
        let rows = vec![
            Row { rank: 1, name: "Junziv.TTV#4352".into(), steam: "Jun".into(), ..Default::default() },
            Row { rank: 2, name: "Same#0001".into(), ..Default::default() },
            Row { rank: 3, name: "Same#0002".into(), ..Default::default() },
        ];
        assert_eq!(find(&rows, "junziv.ttv#4352").unwrap().rank, 1);
        assert_eq!(find(&rows, "Junziv.TTV").unwrap().rank, 1);
        assert_eq!(find(&rows, "jun").unwrap().rank, 1);
        assert!(find(&rows, "Same").is_none());
        assert_eq!(count_same_name(&rows, "same"), 2);
        assert_eq!(count_same_name(&rows, "Same#0001"), 0);
        assert!(find(&rows, "").is_none());
    }

    #[test]
    fn rejects_odd_slugs() {
        assert!(fetch("../x").is_err());
    }
}
