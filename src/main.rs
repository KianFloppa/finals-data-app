//! FINALS DATA for PC (Windows and Linux).
//!
//! The main window IS the website (https://thefinals-data.pages.dev): nothing is rebuilt, every site
//! update shows up in the app at once. App-only parts (the overlay settings on /app/) are written in the
//! site's own code and only appear when the site runs inside the app (window.__FD_APP__).
//!
//! Next to it: a tray icon, the rank watcher (watch.rs), the pop-up overlay (overlay.rs) and the
//! experimental scoreboard reader (scan.rs). Closing the window frees the web view completely; only the
//! small tray part keeps running.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod embark;
mod game_settings;
mod log;
mod net;
mod overlay;
mod ping;
mod scan;
mod settings;
mod signals;
mod stream;
mod system;
mod traymenu;
mod update;
mod watch;

use serde_json::{Value, json};
use settings::Settings;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, Window, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

pub const SITE_LIVE: &str = "https://thefinals-data.pages.dev";

/// The site the app shows. Test builds (debug) can point at a local copy with FD_SITE=http://127.0.0.1:8000.
pub(crate) fn site() -> String {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("FD_SITE") {
        return s.trim_end_matches('/').to_string();
    }
    SITE_LIVE.to_string()
}

fn site_host() -> String {
    site().split("://").nth(1).unwrap_or("").split(['/', ':']).next().unwrap_or("").to_string()
}
/// Local port that makes sure only one copy runs (a second start just opens the first one's window).
const ONE_PORT: u16 = 47_391;
const HELLO: &str = "FINALS-DATA-APP";

pub enum UserEvent {
    Watch(watch::Out),
    Scan(scan::ScanOut),
    SiteIpc(String),
    /// Result of the region ping test (ping.rs), for the site's page.
    Ping(Value),
    OverlayIdle(overlay::Kind),
    Tray(TrayIconEvent),
    Hotkey,
    Menu(MenuEvent),
    Show,
    Update(Option<update::UpdateInfo>, bool),
    /// Result of "Check for updates" (tray or settings page).
    UpdateChecked(Result<Option<update::UpdateInfo>, String>),
    /// 1.3.0: the 1-hour pause from the tray may be over (checked against Settings::pause_until).
    Unpause,
    /// 1.3.1: a pick in the custom tray menu (Windows)
    TrayPick(TrayAction),
}

/// What a tray menu item does (the custom menu on Windows and the system menu on Linux do the same)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAction {
    Open,
    Settings,
    ShowRank,
    Servers,
    Ping,
    Game,
    /// pause on (true) or off (false), without a timer
    Pause(bool),
    PauseHour,
    Update,
    Exit,
}

struct MainWindow {
    window: Window,
    webview: WebView,
}

struct TrayParts {
    _icon: TrayIcon,
    open: MenuItem,
    show: MenuItem,
    settings: MenuItem,
    pause: CheckMenuItem,
    /// 1.3.0
    pause_hour: MenuItem,
    servers: MenuItem,
    ping: MenuItem,
    game: MenuItem,
    update: MenuItem,
    quit: MenuItem,
}

struct App {
    s: Settings,
    shared: Arc<Mutex<Settings>>,
    ctx: WebContext,
    main: Option<MainWindow>,
    toast: Option<overlay::Overlay>,
    panel: Option<overlay::Overlay>,
    tray: Option<TrayParts>,
    watch_tx: Sender<watch::Cmd>,
    status: Value,
    update: Option<update::UpdateInfo>,
    update_msg: String,
    /// a region ping test is running (ping.rs)
    pinging: bool,
    scan_note: String,
    proxy: EventLoopProxy<UserEvent>,
    args: Vec<String>,
    /// Update version already announced with a pop-up; and one waiting for the game to close.
    announced: Option<String>,
    announce_later: bool,
    game_running: bool,
    hotkeys: Option<global_hotkey::GlobalHotKeyManager>,
    hotkey_on: bool,
    /// Last automatic ping test for the server status page (ping.rs, "Help the server status page").
    last_share: Option<std::time::Instant>,
}

/// Ctrl+Shift+F9: show my rank (RegisterHotKey on Windows, XGrabKey on Linux; no keyboard hook).
fn rank_hotkey() -> global_hotkey::hotkey::HotKey {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::F9)
}

fn icon(size: u32) -> Option<Icon> {
    let rgba = if size == 32 { include_bytes!("../assets/icon/icon32.rgba").to_vec() } else { include_bytes!("../assets/icon/icon64.rgba").to_vec() };
    Icon::from_rgba(rgba, size, size).ok()
}

fn os() -> &'static str {
    if cfg!(windows) { "windows" } else { "linux" }
}

/// Only the site itself may talk to the app.
fn from_site(url: &str) -> bool {
    let site = site();
    url == site || url.starts_with(&format!("{site}/")) || url.starts_with(&format!("{site}?")) || url.starts_with(&format!("{site}#"))
}

fn init_script() -> String {
    format!(
        r#"(function () {{
  if (location.hostname !== "{host}") return;
  window.__FD_APP__ = {{ version: "{v}", os: "{os}" }};
  window.__fdSend = function (m) {{ try {{ window.ipc.postMessage(JSON.stringify(m)); }} catch (e) {{}} }};
  var mark = function () {{ if (document.documentElement) document.documentElement.classList.add("inApp"); }};
  mark(); document.addEventListener("DOMContentLoaded", mark);
}})();"#,
        v = update::VERSION,
        os = os(),
        host = site_host()
    )
}

impl App {
    /// One region ping test on its own thread (one at a time). With "Help the server status page" on, the result is
    /// also sent to the status service; `auto` tests (every 10 minutes while the game runs) do only that.
    fn start_ping(&mut self, auto: bool) {
        if self.pinging {
            return;
        }
        self.pinging = true;
        if auto {
            self.last_share = Some(std::time::Instant::now());
        }
        let share = self.s.share_ping;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let r = ping::run(&site());
            if share {
                ping::report(&r);
            }
            let _ = proxy.send_event(UserEvent::Ping(r));
        });
    }

    fn open_main(&mut self, target: &EventLoopWindowTarget<UserEvent>, path: &str) {
        if let Some(m) = &self.main {
            m.window.set_visible(true);
            m.window.set_minimized(false);
            m.window.set_focus();
            if !path.is_empty() {
                let _ = m.webview.load_url(&format!("{}{path}", site()));
            }
            return;
        }
        let window = match WindowBuilder::new()
            .with_title(format!("FINALS DATA for PC {}", update::VERSION))
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 860.0))
            .with_min_inner_size(tao::dpi::LogicalSize::new(400.0, 480.0))
            .with_window_icon(icon(64))
            .with_theme(Some(tao::window::Theme::Dark))
            .build(target)
        {
            Ok(w) => w,
            Err(_) => return,
        };
        let proxy = self.proxy.clone();
        let url = format!("{}{}", site(), if path.is_empty() { "/" } else { path });
        let builder = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_url(url)
            .with_initialization_script(init_script())
            .with_autoplay(true)
            .with_background_color((15, 15, 18, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_navigation_handler(|url| {
                if from_site(&url) || url.starts_with("about:") || url.starts_with("blob:") || url.starts_with("data:")
                    || url.starts_with("https://www.youtube-nocookie.com/")
                {
                    true
                } else {
                    // every other link opens in the normal browser
                    system::open_link(&url);
                    false
                }
            })
            .with_new_window_req_handler(|url, _| {
                if from_site(&url) || url.starts_with("http") {
                    system::open_link(&url);
                }
                NewWindowResponse::Deny
            })
            .with_ipc_handler(move |req| {
                if from_site(&req.uri().to_string()) {
                    let _ = proxy.send_event(UserEvent::SiteIpc(req.body().clone()));
                }
            });
        #[cfg(not(target_os = "linux"))]
        let webview = builder.build(&window);
        #[cfg(target_os = "linux")]
        let webview = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            match window.default_vbox() {
                Some(b) => builder.build_gtk(b),
                None => return,
            }
        };
        if let Ok(webview) = webview {
            self.main = Some(MainWindow { window, webview });
        }
    }

    fn close_main(&mut self) {
        // dropping both frees the web view's memory; the tray keeps the app running
        self.main = None;
        self.install_when_idle();
    }

    fn state(&self) -> Value {
        json!({
            "version": update::VERSION,
            "os": os(),
            "settings": self.s,
            "status": self.status,
            "update": self.update.as_ref().map(|u| json!({"version": u.version, "notes": u.notes})),
            "updateMsg": self.update_msg,
            "scanNote": self.scan_note,
            "tray": self.tray.is_some(),
            "streamPort": stream::PORT,
            "obs": stream::obs_sources(),
            "screen": self.main.as_ref().and_then(|m| m.window.primary_monitor().or_else(|| m.window.current_monitor()))
                .map(|m| json!({"w": m.size().width, "h": m.size().height})),
            "customUp": settings::custom_sound("up").is_some(),
            "customDown": settings::custom_sound("down").is_some(),
        })
    }

    fn push_state(&self) {
        if let Some(m) = &self.main {
            let _ = m.webview.evaluate_script(&format!(
                "window.__fdApp && window.__fdApp.state && window.__fdApp.state({})",
                self.state()
            ));
        }
    }

    /// 1.3.0: wakes the app when a timed pause ends (a thread that sleeps, no polling).
    /// A tray menu pick (custom menu on Windows, system menu on Linux)
    fn tray_action(&mut self, target: &EventLoopWindowTarget<UserEvent>, cf: &mut ControlFlow, a: TrayAction) {
        match a {
            TrayAction::Open => self.open_main(target, ""),
            TrayAction::Settings => self.open_main(target, "/app/"),
            TrayAction::ShowRank => {
                let _ = self.watch_tx.send(watch::Cmd::ShowRank);
            }
            TrayAction::Pause(on) => {
                // the normal pause has no timer (it clears a running 1-hour pause too)
                let s = Settings { paused: on, pause_until: 0, ..self.s.clone() };
                self.apply(s);
            }
            TrayAction::PauseHour => {
                let s = Settings { paused: true, pause_until: watch::now_s() + 3600, ..self.s.clone() };
                self.apply(s);
                self.unpause_timer();
                self.toast(target, &json!({"cls":"info","kicker":"FINALS DATA","big":"","side":"Pop-ups paused",
                    "lines":["Pop-ups are paused for 1 hour, then they turn back on by themselves"],"league":"","sound":""}));
            }
            TrayAction::Servers => self.open_main(target, "/servers/"),
            TrayAction::Ping => self.open_main(target, "/app/ping/"),
            TrayAction::Game => self.open_main(target, "/app/game/"),
            TrayAction::Update => self.install_update(target),
            TrayAction::Exit => *cf = ControlFlow::Exit,
        }
    }

    fn unpause_timer(&self) {
        if self.s.paused && self.s.pause_until > 0 {
            let wait = self.s.pause_until.saturating_sub(watch::now_s());
            let p = self.proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(wait + 1));
                let _ = p.send_event(UserEvent::Unpause);
            });
        }
    }

    fn apply(&mut self, new: Settings) {
        let new = new.clean();
        if new.autostart != self.s.autostart
            && let Err(e) = system::set_autostart(new.autostart) {
                self.update_msg = format!("Could not change start with the computer: {e}");
            }
        if let Some(t) = &self.tray {
            t.pause.set_checked(new.paused);
            let _ = t._icon.set_tooltip(Some(tray_tip(new.paused)));
        }
        self.s = new;
        self.sync_hotkey();
        self.s.save();
        *self.shared.lock().unwrap() = self.s.clone();
        let _ = self.watch_tx.send(watch::Cmd::Settings(self.s.clone()));
        // a moved or resized overlay is placed again on its next pop-up
        if let Some(o) = &mut self.toast {
            o.hide();
        }
        if let Some(o) = &mut self.panel {
            o.hide();
        }
        self.push_state();
    }

    fn sync_hotkey(&mut self) {
        let want = self.s.hotkey;
        if want == self.hotkey_on {
            return;
        }
        if self.hotkeys.is_none() {
            match global_hotkey::GlobalHotKeyManager::new() {
                Ok(m) => self.hotkeys = Some(m),
                Err(e) => {
                    log::log(format!("hotkey not available: {e}"));
                    return;
                }
            }
        }
        if let Some(m) = &self.hotkeys {
            let r = if want { m.register(rank_hotkey()) } else { m.unregister(rank_hotkey()) };
            match r {
                Ok(()) => self.hotkey_on = want,
                Err(e) => {
                    log::log(format!("hotkey Ctrl+Shift+F9: {e}"));
                    self.update_msg = "Ctrl+Shift+F9 is used by another program, so the rank hotkey is off.".into();
                }
            }
        }
    }

    fn ensure_overlay(&mut self, target: &EventLoopWindowTarget<UserEvent>, kind: overlay::Kind) {
        let slot = if kind == overlay::Kind::Toast { &self.toast } else { &self.panel };
        if slot.is_some() {
            return;
        }
        match overlay::create(target, &mut self.ctx, kind, &self.s, self.proxy.clone()) {
            Ok(o) => {
                log::log(format!("overlay window ready ({kind:?})"));
                if kind == overlay::Kind::Toast { self.toast = Some(o) } else { self.panel = Some(o) }
            }
            Err(e) => {
                log::log(format!("overlay window failed: {e}"));
                #[cfg(debug_assertions)]
                eprintln!("overlay error: {e}");
                self.update_msg = format!("The overlay could not start: {e}");
            }
        }
    }

    fn toast(&mut self, target: &EventLoopWindowTarget<UserEvent>, t: &Value) {
        log::log(format!("pop-up: {} {}", t["kicker"].as_str().unwrap_or(""), t["side"].as_str().unwrap_or("")));
        self.ensure_overlay(target, overlay::Kind::Toast);
        let s = self.s.clone();
        if let Some(o) = &mut self.toast {
            o.toast(t, &s);
        }
    }

    /// "Version x is ready" pop-up, once per version, never in the middle of a match.
    fn announce_update(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        let Some(u) = self.update.clone() else { return };
        if !self.s.notify_update || self.announced.as_deref() == Some(u.version.as_str()) {
            return;
        }
        if self.game_running {
            self.announce_later = true;
            return;
        }
        self.announced = Some(u.version.clone());
        self.announce_later = false;
        let mut lines = vec![];
        if !u.notes.is_empty() {
            lines.push(u.notes.clone());
        }
        lines.push("Installs by itself when the app window and the game are closed, or click Update in the tray menu".to_string());
        self.toast(target, &json!({"cls":"info","kicker":"FINALS DATA UPDATE","big":"","side":format!("Version {} is ready", u.version),
            "lines":lines,"league":"","sound":""}));
    }

    fn check_update_now(&mut self) {
        self.update_msg = "Checking for updates...".into();
        self.push_state();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = p.send_event(UserEvent::UpdateChecked(update::check()));
        });
    }

    /// A click on Update: install now, also while THE FINALS runs (the game is a separate program and never notices).
    /// The app comes back the way it was: with its window, or only in the tray.
    fn install_update(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        let Some(u) = self.update.clone() else {
            self.check_update_now();
            return;
        };
        self.update_msg = format!("Updating to {}...", u.version);
        self.push_state();
        if let Err(e) = update::install(&u, &self.args, self.main.is_none()) {
            self.update_msg = format!("The update did not work: {e}");
            self.toast(target, &json!({"cls":"info","kicker":"FINALS DATA UPDATE","big":"","side":"The update did not work",
                "lines":[e, "Try again from the tray menu, or download the app again from the site"],"league":"","sound":""}));
            self.push_state();
        }
    }

    /// Installs a waiting update by itself when nobody is using the app: only in the tray and THE FINALS closed.
    fn install_when_idle(&mut self) {
        if let Some(u) = self.update.clone()
            && self.main.is_none() && !self.game_running && system::game_pid().is_none()
                && let Err(e) = update::install(&u, &self.args, true) {
                    self.update_msg = format!("The update did not work: {e}");
                }
    }

    fn on_site(&mut self, target: &EventLoopWindowTarget<UserEvent>, msg: &str) {
        #[cfg(debug_assertions)]
        eprintln!("site says: {msg}");
        let Ok(v) = serde_json::from_str::<Value>(msg) else { return };
        match v["t"].as_str().unwrap_or("") {
            "hello" => self.push_state(),
            "set" => {
                // merge the changed fields into the current settings; clean() checks every value
                let mut cur = serde_json::to_value(&self.s).unwrap_or_default();
                if let (Some(c), Some(n)) = (cur.as_object_mut(), v["s"].as_object()) {
                    for (k, val) in n {
                        if c.contains_key(k) {
                            c.insert(k.clone(), val.clone());
                        }
                    }
                }
                if let Ok(s) = serde_json::from_value::<Settings>(cur) {
                    self.apply(s);
                }
            }
            "me" => {
                if let Some(name) = v["name"].as_str() {
                    let s = Settings { player: name.to_string(), ..self.s.clone() };
                    self.apply(s);
                }
            }
            "test" => match v["what"].as_str().unwrap_or("") {
                "drop" => self.toast(target, &json!({"cls":"down","kicker":"RANKED","big":"#2,140","side":"down 160 places","from":1980,
                    "lines":["-312 RS, now 40,908","Down to Diamond 3"],"league":"diamond-3","sound":"down"})),
                "panel" => {
                    self.ensure_overlay(target, overlay::Kind::Panel);
                    let s = self.s.clone();
                    let p = json!({"title":"LOBBY: TEAM DEATHMATCH","chosen":"Team Deathmatch","players":[
                        {"name":"Example#0001","rank":12,"league":"ruby","leagueName":"","score":68120,"unit":"points","board":"Team Deathmatch","best":false,"also":"Ranked Ruby #12","club":"ABC","me":false,"more":0},
                        {"name":"You#1234","rank":1562,"league":"","leagueName":"","score":1904,"unit":"points","board":"Team Deathmatch","best":false,"also":"","club":"","me":true,"more":0},
                        {"name":"Another#4321","rank":311,"league":"","leagueName":"","score":5005,"unit":"points","board":"Blast Off","best":true,"also":"","club":"","me":false,"more":0}],
                        "note":"Test: this is how lobby ranks shows a lobby."});
                    if let Some(o) = &mut self.panel {
                        o.panel(&p, &s, false);
                    }
                }
                "sound" => {
                    self.ensure_overlay(target, overlay::Kind::Toast);
                    let mut name = v["name"].as_str().unwrap_or("rhea").to_string();
                    if name == "custom" {
                        name = if v["which"] == "down" { "custom_down".into() } else { "custom_up".into() };
                    }
                    if let Some(o) = &self.toast {
                        o.play(&name, self.s.volume);
                    }
                }
                _ => self.toast(target, &json!({"cls":"up","kicker":"RANKED","big":"#1,980","side":"up 160 places","from":2140,
                    "lines":["+312 RS, now 41,220","Promoted to Diamond 2"],"league":"diamond-2","sound":"up"})),
            },
            "check" => {
                let _ = self.watch_tx.send(watch::Cmd::CheckNow);
            }
            "ping" => {
                // region ping test (ping.rs): a few seconds on its own thread, one test at a time
                self.start_ping(false);
            }
            "checkupdate" => self.check_update_now(),
            "resetsession" => {
                let _ = self.watch_tx.send(watch::Cmd::ResetSession);
            }
            "game" => {
                // the "Game settings" tab: THE FINALS' own menu settings file
                let op = v["op"].as_str().unwrap_or("get");
                let result: Result<Option<bool>, String> = match op {
                    "save" => v["values"].as_object().ok_or("nothing to save".to_string()).and_then(game_settings::save_values).map(Some),
                    "lock" => game_settings::set_locked(v["on"].as_bool().unwrap_or(false)).map(|_| None),
                    "savemine" => game_settings::save_mine().map(|_| None),
                    "applymine" => game_settings::apply_mine().map(Some),
                    "undo" => game_settings::undo().map(Some),
                    "open" => {
                        game_settings::open_folder();
                        Ok(None)
                    }
                    _ => Ok(None),
                };
                let msg = match (op, &result) {
                    (_, Err(e)) => e.clone(),
                    ("save" | "applymine" | "undo", Ok(Some(true))) => "Saved. The game is running, so the file is locked until it closes; the new values apply on its next start.".into(),
                    ("save" | "applymine" | "undo", Ok(_)) => "Saved. The new values apply the next time THE FINALS starts.".into(),
                    ("savemine", Ok(_)) => "Saved as your settings. Put them back any time, for example after a patch resets them.".into(),
                    ("lock", Ok(_)) => if v["on"].as_bool() == Some(true) { "Locked: the game can't overwrite these values.".into() } else { "Unlocked: the game saves its menu changes again.".into() },
                    _ => String::new(),
                };
                let mut st = game_settings::state();
                st["msg"] = json!(msg);
                st["ok"] = json!(result.is_ok());
                if let Some(m) = &self.main {
                    let _ = m.webview.evaluate_script(&format!("window.__fdApp && window.__fdApp.game && window.__fdApp.game({st})"));
                }
            }
            "restore" => {
                // a backup file or code from the site: every overlay setting in it, checked like any other change
                if let Some(n) = v["s"].as_object() {
                    let mut cur = serde_json::to_value(&self.s).unwrap_or_default();
                    if let Some(c) = cur.as_object_mut() {
                        for (k, val) in n {
                            if c.contains_key(k) {
                                c.insert(k.clone(), val.clone());
                            }
                        }
                    }
                    if let Ok(s) = serde_json::from_value::<Settings>(cur) {
                        self.apply(s);
                    }
                }
            }
            "reset" => {
                // "keys": one section's settings; no keys: everything (the player name always stays)
                let keys: Option<Vec<String>> =
                    v["keys"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(String::from)).collect());
                let s = settings::reset(&self.s, keys.as_deref());
                self.apply(s);
            }
            "soundfile" => {
                // the player's own sound: a data URL from a file they picked on the settings page
                let which = v["which"].as_str().unwrap_or("");
                let data = v["data"].as_str().unwrap_or("");
                match settings::save_custom_sound(which, data) {
                    Ok(()) => {
                        let mut s = self.s.clone();
                        if which == "up" { s.sound_up = "custom".into() } else { s.sound_down = "custom".into() }
                        self.update_msg.clear();
                        self.apply(s);
                        for o in [&self.toast, &self.panel].into_iter().flatten() {
                            o.load_custom_sounds();
                        }
                    }
                    Err(e) => {
                        self.update_msg = e;
                        self.push_state();
                    }
                }
            }
            "show" => {
                let _ = self.watch_tx.send(watch::Cmd::ShowRank);
            }
            "update" => self.install_update(target),
            "open" => {
                if let Some(u) = v["url"].as_str() {
                    system::open_link(u);
                }
            }
            _ => {}
        }
    }
}

/// A second start of the app only asks the running one to show its window.
fn single_instance(proxy: EventLoopProxy<UserEvent>, just_updated: bool) -> bool {
    let mut bound = TcpListener::bind(("127.0.0.1", ONE_PORT));
    // right after an update the old copy may still hold the port for a moment: wait for it instead of handing over
    // to it (it is about to exit, both would be gone)
    let mut waited = 0;
    while bound.is_err() && just_updated && waited < 50 {
        std::thread::sleep(Duration::from_millis(100));
        waited += 1;
        bound = TcpListener::bind(("127.0.0.1", ONE_PORT));
    }
    match bound {
        Ok(l) => {
            std::thread::spawn(move || {
                for c in l.incoming().flatten() {
                    let mut line = String::new();
                    let mut r = BufReader::new(&c);
                    let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
                    if r.read_line(&mut line).is_ok() && line.trim() == format!("{HELLO} show") {
                        let _ = (&c).write_all(format!("{HELLO} ok\n").as_bytes());
                        let _ = proxy.send_event(UserEvent::Show);
                    }
                }
            });
            true
        }
        Err(_) => {
            // the port is taken: either our own first copy (then it answers) or some other program
            if let Ok(mut c) = TcpStream::connect_timeout(&([127, 0, 0, 1], ONE_PORT).into(), Duration::from_secs(2)) {
                let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = c.write_all(format!("{HELLO} show\n").as_bytes());
                let mut line = String::new();
                if BufReader::new(&c).read_line(&mut line).is_ok() && line.starts_with(HELLO) {
                    return false;
                }
            }
            true
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--ping-test") {
        // no window, no update, no second-instance check: measure, print, exit (cloud check of the ping endpoints)
        ping::cli(&site());
        return;
    }
    let start_hidden = args.iter().any(|a| a == "--tray");
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() && std::path::Path::new("/proc/driver/nvidia").exists() {
        // WebKitGTK shows blank windows on some NVIDIA drivers without this
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let just_updated = args.iter().any(|a| a == "--updated");
    if !single_instance(proxy.clone(), just_updated) {
        return;
    }
    update::cleanup_old();
    // updates first: a new version installs before any window opens (a second or two). Slow or no internet: the app
    // opens after a few seconds anyway and tries again in the background.
    if !just_updated {
        match update::check_within(Duration::from_secs(4)) {
            Ok(Some(info)) => {
                if let Err(e) = update::install(&info, &args, start_hidden) {
                    eprintln!("update failed: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => log::log(format!("update check at start failed: {e}")),
        }
    }
    #[cfg(target_os = "linux")]
    system::menu_entry();

    let s = Settings::load();
    let shared = Arc::new(Mutex::new(s.clone()));
    let cache: watch::RankedCache = Arc::new(Mutex::new(None));
    let stream_state: watch::StreamShared = Arc::new(Mutex::new(json!({})));
    stream::start(stream_state.clone(), shared.clone());

    // rank watcher
    let (watch_tx, watch_rx) = std::sync::mpsc::channel();
    {
        let p = proxy.clone();
        let w = watch::Watcher::new(s.clone(), watch_rx, Box::new(move |o| { let _ = p.send_event(UserEvent::Watch(o)); }), cache.clone(), stream_state.clone());
        std::thread::Builder::new().name("rank-watch".into()).spawn(move || w.run()).ok();
    }
    // scoreboard reader (sleeps unless it is switched on and the game runs)
    {
        let p = proxy.clone();
        let (sh, c, st) = (shared.clone(), cache.clone(), stream_state.clone());
        std::thread::Builder::new()
            .name("scoreboard".into())
            .spawn(move || scan::run(sh, c, st, Box::new(move |o| { let _ = p.send_event(UserEvent::Scan(o)); })))
            .ok();
    }
    // updates: checked above before anything opened; again after 2 minutes (in case the internet was not up yet),
    // then every 30 minutes
    {
        let p = proxy.clone();
        std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(120));
                let mut first = true;
                loop {
                    if let Ok(u) = update::check() {
                        let _ = p.send_event(UserEvent::Update(u, first));
                    }
                    first = false;
                    // version.json is tiny; every 30 minutes means a new version is noticed the same session
                    std::thread::sleep(Duration::from_secs(30 * 60));
                }
            })
            .ok();
    }
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Tray(e)); }));
        let p = proxy.clone();
        let p = Mutex::new(p);
        MenuEvent::set_event_handler(Some(Arc::new(move |e| { let _ = p.lock().unwrap().send_event(UserEvent::Menu(e)); })));
    }

    let first_run = s.player.is_empty();
    let mut app = App {
        s,
        shared,
        ctx: WebContext::new(Some(settings::data_dir().join("webview"))),
        main: None,
        toast: None,
        panel: None,
        tray: None,
        watch_tx,
        status: json!({}),
        update: None,
        update_msg: String::new(),
        pinging: false,
        scan_note: String::new(),
        proxy,
        args,
        announced: None,
        announce_later: false,
        game_running: false,
        last_share: None,
        hotkeys: None,
        hotkey_on: false,
    };

    event_loop.run(move |event, target, cf| {
        *cf = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                log::log(format!("FINALS DATA {} started", update::VERSION));
                app.tray = make_tray();
                // a 1-hour pause from before a restart: end it now if it is over, else wake up when it is
                if app.s.paused && app.s.pause_until > 0 {
                    if watch::now_s() >= app.s.pause_until {
                        let s = Settings { paused: false, pause_until: 0, ..app.s.clone() };
                        app.apply(s);
                    } else {
                        app.unpause_timer();
                    }
                }
                {
                    let p = app.proxy.clone();
                    global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(move |e: global_hotkey::GlobalHotKeyEvent| {
                        if e.state == global_hotkey::HotKeyState::Pressed {
                            let _ = p.send_event(UserEvent::Hotkey);
                        }
                    }));
                }
                app.sync_hotkey();
                // "updated" pop-up: from the notes the old version left, or simply because the version changed
                let last_file = settings::config_dir().join("last-version.txt");
                let last = std::fs::read_to_string(&last_file).ok().map(|v| v.trim().to_string());
                let _ = std::fs::create_dir_all(settings::config_dir());
                let _ = std::fs::write(&last_file, update::VERSION);
                let notice = update::take_notice().or_else(|| {
                    last.filter(|l| update::is_newer(update::VERSION, l)).map(|_| (update::VERSION.to_string(), String::new()))
                });
                if let Some((ver, notes)) = notice
                    && app.s.notify_update {
                        let mut lines = vec![];
                        if !notes.is_empty() {
                            lines.push(notes);
                        }
                        app.toast(target, &json!({"cls":"up","kicker":"FINALS DATA UPDATED","big":"","side":format!("Now on version {ver}"),
                            "lines":lines,"league":"","sound":""}));
                    }
                if !start_hidden || app.tray.is_none() {
                    #[cfg(debug_assertions)]
                    let start = std::env::var("FD_PATH").unwrap_or_else(|_| if first_run { "/app/".into() } else { String::new() });
                    #[cfg(not(debug_assertions))]
                    let start = if first_run { "/app/".to_string() } else { String::new() };
                    app.open_main(target, &start);
                }
                // test builds: FD_DEMO=1 shows a test pop-up and the panel a few seconds after start
                #[cfg(debug_assertions)]
                if std::env::var_os("FD_DEMO").is_some() {
                    let p = app.proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(6));
                        let _ = p.send_event(UserEvent::SiteIpc(r#"{"t":"test","what":"toast"}"#.into()));
                        std::thread::sleep(Duration::from_millis(1500));
                        let _ = p.send_event(UserEvent::SiteIpc(r#"{"t":"test","what":"drop"}"#.into()));
                        let _ = p.send_event(UserEvent::SiteIpc(r#"{"t":"test","what":"panel"}"#.into()));
                    });
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if app.main.as_ref().is_some_and(|m| m.window.id() == window_id) {
                    if app.s.close_to_tray && app.tray.is_some() {
                        app.close_main();
                    } else {
                        *cf = ControlFlow::Exit;
                    }
                }
            }
            Event::UserEvent(UserEvent::Show) => app.open_main(target, ""),
            Event::UserEvent(UserEvent::SiteIpc(m)) => app.on_site(target, &m),
            Event::UserEvent(UserEvent::Ping(r)) => {
                app.pinging = false;
                if let Some(m) = &app.main {
                    let _ = m.webview.evaluate_script(&format!("window.__fdApp && window.__fdApp.ping && window.__fdApp.ping({r})"));
                }
            }
            Event::UserEvent(UserEvent::OverlayIdle(kind)) => {
                let o = if kind == overlay::Kind::Toast { &mut app.toast } else { &mut app.panel };
                if let Some(o) = o {
                    o.hide();
                }
            }
            Event::UserEvent(UserEvent::Watch(watch::Out::Toast(t))) => app.toast(target, &t),
            Event::UserEvent(UserEvent::Watch(watch::Out::Resolved(name))) => {
                if !name.eq_ignore_ascii_case(&app.s.player) {
                    let s = Settings { player: name, ..app.s.clone() };
                    app.apply(s);
                }
            }
            Event::UserEvent(UserEvent::Watch(watch::Out::Status(st))) => {
                // get the overlay ready while the game loads, so the first pop-up needs no setup
                if st["game"] == true && app.s.overlay {
                    app.ensure_overlay(target, overlay::Kind::Toast);
                    if app.s.scanner {
                        app.ensure_overlay(target, overlay::Kind::Panel);
                    }
                }
                let running = st["game"] == true;
                let closed_now = app.game_running && !running;
                // "Help the server status page": one quiet test every 10 minutes while THE FINALS runs
                if running && app.s.share_ping && app.last_share.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(600)) {
                    app.start_ping(true);
                }
                app.game_running = running;
                app.status = st;
                app.push_state();
                if closed_now {
                    app.install_when_idle();
                }
                if closed_now && app.announce_later {
                    app.announce_update(target);
                }
                if closed_now {
                    game_settings::auto_unlock();
                }
            }
            Event::UserEvent(UserEvent::Scan(scan::ScanOut::Panel(p))) => {
                app.scan_note.clear();
                app.ensure_overlay(target, overlay::Kind::Panel);
                let s = app.s.clone();
                if let Some(o) = &mut app.panel {
                    o.panel(&p, &s, true);
                }
            }
            Event::UserEvent(UserEvent::Scan(scan::ScanOut::PanelHide)) => {
                if let Some(o) = &mut app.panel {
                    o.panel_hide();
                }
            }
            Event::UserEvent(UserEvent::Scan(scan::ScanOut::Note(n))) => {
                // a problem with lobby ranks shows as a pop-up, once per problem, instead of only on the settings page
                if n != app.scan_note && app.s.overlay {
                    app.toast(target, &json!({"cls":"info","kicker":"LOBBY RANKS","big":"","side":"Could not read the scoreboard",
                        "lines":[n.clone()],"league":"","sound":""}));
                }
                app.scan_note = n;
                app.push_state();
            }
            Event::UserEvent(UserEvent::Update(u, _)) => {
                if let Some(info) = u {
                    if let Some(t) = &app.tray {
                        t.update.set_text(format!("Update from {} to {}", update::VERSION, info.version));
                    }
                    app.update = Some(info);
                    app.install_when_idle(); // returns only if the app is in use or the update failed
                    app.push_state();
                    app.announce_update(target);
                }
            }
            Event::UserEvent(UserEvent::UpdateChecked(r)) => {
                match r {
                    Ok(Some(info)) => {
                        // the player asked: install right away
                        if let Some(t) = &app.tray {
                            t.update.set_text(format!("Update from {} to {}", update::VERSION, info.version));
                        }
                        app.update = Some(info);
                        app.install_update(target); // returns only if it failed (it says why)
                    }
                    Ok(None) => {
                        if let Some(t) = &app.tray {
                            t.update.set_text(format!("Version {}: up to date", update::VERSION));
                        }
                        app.update_msg = format!("You have the newest version ({}).", update::VERSION);
                        app.toast(target, &json!({"cls":"info","kicker":"FINALS DATA","big":"","side":"Up to date",
                            "lines":[format!("You have the newest version, {}", update::VERSION)],"league":"","sound":""}));
                    }
                    Err(e) => {
                        log::log(format!("update check failed: {e}"));
                        app.update_msg = format!("Could not check for updates: {e}");
                        app.toast(target, &json!({"cls":"info","kicker":"FINALS DATA UPDATE","big":"","side":"Could not check for updates",
                            "lines":[e],"league":"","sound":""}));
                    }
                }
                app.push_state();
            }
            Event::UserEvent(UserEvent::Unpause) => {
                if app.s.paused && app.s.pause_until > 0 && watch::now_s() >= app.s.pause_until {
                    log::log("1-hour pause over");
                    let s = Settings { paused: false, pause_until: 0, ..app.s.clone() };
                    app.apply(s);
                }
            }
            Event::UserEvent(UserEvent::Hotkey) => {
                log::log("hotkey Ctrl+Shift+F9");
                let _ = app.watch_tx.send(watch::Cmd::ShowRankNow);
            }
            Event::UserEvent(UserEvent::Tray(e)) => {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    app.open_main(target, "");
                }
                // Windows: the custom menu (same look as Floppa StreamChat's and Floppa Studio's) at the mouse
                #[cfg(windows)]
                if let TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, position, .. } = e {
                    if let Some(t) = &app.tray {
                        let list = tray_items(t, app.s.paused);
                        let actions: Vec<TrayAction> = list.iter().map(|x| x.1).collect();
                        let items = list.into_iter().map(|x| x.0).collect();
                        let p = Mutex::new(app.proxy.clone());
                        traymenu::show(position.x as i32, position.y as i32, items, Arc::new(move |i| {
                            if let Some(a) = actions.get(i) {
                                let _ = p.lock().unwrap().send_event(UserEvent::TrayPick(*a));
                            }
                        }));
                    }
                }
            }
            Event::UserEvent(UserEvent::TrayPick(a)) => app.tray_action(target, cf, a),
            Event::UserEvent(UserEvent::Menu(e)) => {
                let Some(t) = &app.tray else { return };
                let id = e.id();
                let a = if id == t.open.id() {
                    TrayAction::Open
                } else if id == t.settings.id() {
                    TrayAction::Settings
                } else if id == t.show.id() {
                    TrayAction::ShowRank
                } else if id == t.pause.id() {
                    TrayAction::Pause(t.pause.is_checked())
                } else if id == t.pause_hour.id() {
                    TrayAction::PauseHour
                } else if id == t.servers.id() {
                    TrayAction::Servers
                } else if id == t.ping.id() {
                    TrayAction::Ping
                } else if id == t.game.id() {
                    TrayAction::Game
                } else if id == t.update.id() {
                    TrayAction::Update
                } else if id == t.quit.id() {
                    TrayAction::Exit
                } else {
                    return;
                };
                app.tray_action(target, cf, a);
            }
            _ => {}
        }
    });
}

/// The custom tray menu's items (Windows), in the order of the system menu on Linux
#[cfg(windows)]
fn tray_items(t: &TrayParts, paused: bool) -> Vec<(traymenu::Item, TrayAction)> {
    let it = |label: String, line_above: bool, a: TrayAction| (traymenu::Item { label, line_above }, a);
    vec![
        it("Open FINALS DATA".into(), false, TrayAction::Open),
        it("Overlay settings".into(), false, TrayAction::Settings),
        it("Show my rank now".into(), false, TrayAction::ShowRank),
        it("Server status".into(), true, TrayAction::Servers),
        it("Ping test".into(), false, TrayAction::Ping),
        it("Game settings".into(), false, TrayAction::Game),
        // no check marks in the custom menu: the item says what it does
        it(if paused { "Turn pop-ups back on".into() } else { "Pause pop-ups".into() }, true, TrayAction::Pause(!paused)),
        it("Pause pop-ups for 1 hour".into(), false, TrayAction::PauseHour),
        // the same text as the system menu item ("Version x: check for updates", "...: up to date", "Update from ...")
        it(t.update.text(), true, TrayAction::Update),
        it("Exit".into(), false, TrayAction::Exit),
    ]
}

/// The tray icon's text: the version, and whether pop-ups are paused (easy to miss otherwise).
fn tray_tip(paused: bool) -> String {
    if paused {
        format!("FINALS DATA {}: pop-ups paused", update::VERSION)
    } else {
        format!("FINALS DATA {}", update::VERSION)
    }
}

fn make_tray() -> Option<TrayParts> {
    let open = MenuItem::new("Open FINALS DATA", true, None);
    let show = MenuItem::new("Show my rank now", true, None);
    let settings = MenuItem::new("Overlay settings", true, None);
    let pause = CheckMenuItem::new("Pause pop-ups", true, Settings::load().paused, None);
    let pause_hour = MenuItem::new("Pause pop-ups for 1 hour", true, None);
    let servers = MenuItem::new("Server status", true, None);
    let ping = MenuItem::new("Ping test", true, None);
    let game = MenuItem::new("Game settings", true, None);
    let update = MenuItem::new(format!("Version {}: check for updates", update::VERSION), true, None);
    // "Exit" like Floppa StreamChat and Floppa Studio (and Windows apps in general)
    let quit = MenuItem::new("Exit", true, None);
    let menu = Menu::new();
    // the same order as Floppa StreamChat's and Floppa Studio's menus: the app first, Check for updates and Exit at the
    // bottom (a line keeps Update apart from Pause, they used to sit next to each other and got mixed up)
    menu.append_items(&[
        &open, &settings, &show, &PredefinedMenuItem::separator(), &servers, &ping, &game, &PredefinedMenuItem::separator(),
        &pause, &pause_hour, &PredefinedMenuItem::separator(), &update, &quit,
    ])
    .ok()?;
    let rgba = include_bytes!("../assets/icon/icon32.rgba").to_vec();
    let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).ok()?;
    let builder = TrayIconBuilder::new();
    // Windows: no system menu; a right click opens the custom one (traymenu.rs)
    #[cfg(not(windows))]
    let builder = builder.with_menu(Box::new(menu));
    #[cfg(windows)]
    let _ = menu;
    let tray = builder
        .with_menu_on_left_click(false)
        .with_tooltip(tray_tip(Settings::load().paused))
        .with_icon(icon)
        .build()
        .ok()?;
    Some(TrayParts { _icon: tray, open, show, settings, pause, pause_hour, servers, ping, game, update, quit })
}
