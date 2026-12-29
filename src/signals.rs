//! Learning when a match starts and ends, for free (1.0.10). THE FINALS writes no log and sends no status to
//! Steam, so the app notes two signals while the game runs and writes them to log.txt:
//!
//! - the game's open network ports (UDP), like `netstat` or Resource Monitor show them. A match server connection
//!   should be one port that stays open for the whole match. Only ports that stay open 20 s or longer are noted, so
//!   short pings never fill the log.
//! - when the game writes one of its save files (SaveGames\*.sav), for example the commentators' line history.
//!
//! Nothing here touches the game: it reads the system's port table and file times, never the game's memory or
//! traffic. No pop-ups come from this yet: after a play session the log shows which signal lines up with matches.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// A port that stays open this long counts (a match lasts minutes, pings last a second).
const LONG: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Probe {
    ports: HashMap<u16, (Instant, bool, bool)>, // open UDP ports of the game: since when, long-lived yet, open at start
    saves: HashMap<String, SystemTime>,
    last: Option<Instant>,
    started: bool,
}

fn mins(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}m{:02}s", s / 60, s % 60)
}

impl Probe {
    /// The game closed: start over next time.
    pub fn reset(&mut self) {
        *self = Probe::default();
    }

    /// Every 5 s while the game runs. Costs well under a millisecond.
    pub fn tick(&mut self, pids: &[u32]) {
        if pids.is_empty() || self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        if let Some(now) = udp_ports(pids) {
            let first = !self.started;
            for p in &now {
                self.ports.entry(*p).or_insert((Instant::now(), false, first));
            }
            let mut notes = vec![];
            let closed: Vec<u16> = self.ports.keys().filter(|p| !now.contains(p)).copied().collect();
            for p in closed {
                if let Some((since, long, _)) = self.ports.remove(&p)
                    && long {
                        notes.push(format!("closed after {}", mins(since.elapsed())));
                    }
            }
            for (since, long, at_start) in self.ports.values_mut() {
                if !*long && since.elapsed() >= LONG {
                    *long = true;
                    // ports that were already open when the app first looked may be the menu's own
                    notes.push(if *at_start { "open at start".to_string() } else { "opened".to_string() });
                }
            }
            if !notes.is_empty() {
                let long = self.ports.values().filter(|(_, l, _)| *l).count();
                crate::log::log(format!("signal: game ports {} ({long} long-lived open)", summary(&notes)));
            }
        }
        // its menu writes a changed setting or key at once: words and names worth knowing (only reads the player's own files)
        crate::game_settings::learn_now();
        for (name, t) in save_times() {
            let changed = self.saves.get(&name).is_some_and(|old| *old != t);
            if changed {
                crate::log::log(format!("signal: game saved {name}"));
                if name.contains("KeyBindings") {
                    crate::keybinds::learn_now();
                }
            }
            self.saves.insert(name, t);
        }
        self.started = true;
    }
}

/// "opened, opened, closed after 2m00s, closed after 2m00s" -> "2 opened, 2 closed after 2m00s": one short line.
fn summary(notes: &[String]) -> String {
    let mut seen: Vec<(&str, usize)> = vec![];
    for n in notes {
        match seen.iter_mut().find(|(t, _)| *t == n.as_str()) {
            Some((_, c)) => *c += 1,
            None => seen.push((n.as_str(), 1)),
        }
    }
    seen.iter().map(|(t, c)| format!("{c} {t}")).collect::<Vec<_>>().join(", ")
}

/// THE FINALS' save files folder (next to its settings file).
pub(crate) fn save_dir() -> Option<PathBuf> {
    Some(crate::game_settings::path().parent()?.parent()?.parent()?.join("SaveGames"))
}

fn save_times() -> Vec<(String, SystemTime)> {
    let Some(dir) = save_dir() else { return vec![] };
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.ends_with(".sav") || name.contains("PreUpgrade") {
                return None;
            }
            Some((name, e.metadata().ok()?.modified().ok()?))
        })
        .collect()
}

/// The UDP ports the game's processes have open (IPv4 and IPv6), from the system's port table.
#[cfg(windows)]
fn udp_ports(pids: &[u32]) -> Option<Vec<u16>> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedUdpTable, MIB_UDP6ROW_OWNER_PID, MIB_UDP6TABLE_OWNER_PID, MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID,
        UDP_TABLE_OWNER_PID,
    };
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    let mut out = vec![];
    let mut any = false;
    for af in [AF_INET, AF_INET6] {
        let mut size = 0u32;
        unsafe {
            GetExtendedUdpTable(None, &mut size, false, af, UDP_TABLE_OWNER_PID, 0);
        }
        if size == 0 || size > 16 * 1024 * 1024 {
            continue;
        }
        // u64 storage keeps the table aligned; a little extra room in case it grew in between
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 64];
        size = (buf.len() * 8) as u32;
        let r = unsafe { GetExtendedUdpTable(Some(buf.as_mut_ptr() as *mut _), &mut size, false, af, UDP_TABLE_OWNER_PID, 0) };
        if r != 0 {
            continue;
        }
        any = true;
        unsafe {
            if af == AF_INET {
                let t = &*(buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
                let rows: &[MIB_UDPROW_OWNER_PID] = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
                out.extend(rows.iter().filter(|r| pids.contains(&r.dwOwningPid)).map(|r| u16::from_be(r.dwLocalPort as u16)));
            } else {
                let t = &*(buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID);
                let rows: &[MIB_UDP6ROW_OWNER_PID] = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
                out.extend(rows.iter().filter(|r| pids.contains(&r.dwOwningPid)).map(|r| u16::from_be(r.dwLocalPort as u16)));
            }
        }
    }
    any.then_some(out)
}

/// Linux (Proton): the game's socket numbers from /proc/<pid>/fd, matched with /proc/net/udp and udp6.
#[cfg(not(windows))]
fn udp_ports(pids: &[u32]) -> Option<Vec<u16>> {
    let mut inodes = std::collections::HashSet::new();
    for pid in pids {
        let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for e in rd.flatten() {
            if let Ok(l) = std::fs::read_link(e.path()) {
                let l = l.to_string_lossy();
                if let Some(n) = l.strip_prefix("socket:[").and_then(|x| x.strip_suffix(']')) {
                    inodes.insert(n.to_string());
                }
            }
        }
    }
    let mut out = vec![];
    for f in ["/proc/net/udp", "/proc/net/udp6"] {
        let Ok(t) = std::fs::read_to_string(f) else { continue };
        out.extend(parse_proc_udp(&t, &inodes));
    }
    Some(out)
}

#[cfg(not(windows))]
fn parse_proc_udp(table: &str, inodes: &std::collections::HashSet<String>) -> Vec<u16> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let inode = f.get(9)?;
            if !inodes.contains(*inode) {
                return None;
            }
            let port = f.get(1)?.rsplit(':').next()?;
            u16::from_str_radix(port, 16).ok()
        })
        .collect()
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::{mins, parse_proc_udp};
    use std::time::Duration;

    #[test]
    fn reads_the_linux_port_table() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n\
                 \x20 12: 00000000:1F90 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 55555 2 0 0\n\
                 \x20 13: 00000000:0035 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 66666 2 0 0\n";
        let mine: std::collections::HashSet<String> = ["55555".to_string()].into_iter().collect();
        assert_eq!(parse_proc_udp(t, &mine), vec![8080]);
        assert_eq!(mins(Duration::from_secs(552)), "9m12s");
        let n: Vec<String> = ["open at start", "open at start", "closed after 2m00s", "open at start"].iter().map(|s| s.to_string()).collect();
        assert_eq!(super::summary(&n), "3 open at start, 1 closed after 2m00s");
    }
}
