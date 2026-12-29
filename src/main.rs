//! FINALS-DATA for PC (Windows and Linux).
//!
//! The main window IS the website (https://finals-data.app): nothing is rebuilt, every site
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
mod keybinds;
mod log;
mod net;
mod overlay;
mod ping;
mod reader;
mod scan;
mod settings;
mod signals;
mod stream;
mod system;
mod traymenu;
#[cfg(target_os = "linux")]
mod linuxtray;
#[cfg(target_os = "linux")]
mod kdekeys;
mod update;
mod watch;

use serde_json::{Value, json};
use settings::Settings;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, Window, WindowBuilder};
#[cfg(windows)]
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

pub const SITE_LIVE: &str = "https://finals-data.app";
/// Where the site lived until 1.10.0. The web view keeps profile, favorites and playlists for each address, so the first start of
/// 1.11.0 opens the old one: its page (move.js) hands them over and goes on to the new one. After that it is never opened again.
const SITE_OLD: &str = "https://thefinals-data.pages.dev";

fn moved_file() -> std::path::PathBuf {
    // not "moved": 1.11.0 wrote that one also when the new address could not be opened yet
    settings::data_dir().join("came-over")
}

/// The new address is young: some routers and providers remember for a while that it did not exist, and some networks block new names.
/// Then the app stays on the old one, which goes on working. 1: use the old one
static ONLY_OLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn only_old() -> bool {
    ONLY_OLD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Can both names be found? Asks on its own thread (the start waits 2 seconds at most), and again every minute until the new one is there.
fn look_for_the_new_address() {
    let found = |site: &str| std::net::ToSocketAddrs::to_socket_addrs(&(site.trim_start_matches("https://"), 443)).is_ok_and(|mut a| a.next().is_some());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let old = !found(SITE_LIVE) && found(SITE_OLD);
            ONLY_OLD.store(old, std::sync::atomic::Ordering::Relaxed);
            let _ = tx.send(());
            if !old {
                break;
            }
            std::thread::sleep(Duration::from_secs(60));
        }
    });
    let _ = rx.recv_timeout(Duration::from_secs(2));
}

/// The address to open first
fn first_site() -> String {
    let s = site();
    if s == SITE_LIVE && !moved_file().exists() { SITE_OLD.to_string() } else { s }
}

fn under(url: &str, site: &str) -> bool {
    url.strip_prefix(site).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The site the app shows. Test builds (debug) can point at a local copy with FD_SITE=http://127.0.0.1:8000.
pub(crate) fn site() -> String {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("FD_SITE") {
        return s.trim_end_matches('/').to_string();
    }
    if only_old() { SITE_OLD } else { SITE_LIVE }.to_string()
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
    #[cfg(windows)]
    Tray(TrayIconEvent),
    Hotkey(u32),
    #[cfg(target_os = "linux")]
    KdeKey(Key),
    /// the game has the focus again, while the app was over it
    OverLeft,
    /// the app was over the game a minute ago
    OverOld,
    /// something of ours is on the screen (or waits for it): is the game still in front?
    Look,
    Show,
    Update(Option<update::UpdateInfo>, bool),
    /// Result of "Check for updates" (tray or settings page).
    UpdateChecked(Result<Option<update::UpdateInfo>, String>),
    /// 1.3.0: the 1-hour pause from the tray may be over (checked against Settings::pause_until).
    Unpause,
    /// 1.3.1: a pick in the custom tray menu (Windows)
    TrayPick(TrayAction),
}

/// What a tray menu item does
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAction {
    Play,
    Open,
    /// the app over the game, like its key
    Over,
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

/// What a hotkey does
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Rank,
    Over,
    Aim,
}
#[cfg(target_os = "linux")]
impl Key {
    const ALL: [Key; 3] = [Key::Rank, Key::Over, Key::Aim];
    /// The name KDE keeps it under
    fn word(self) -> &'static str {
        match self {
            Key::Rank => "rank",
            Key::Over => "over",
            Key::Aim => "aim",
        }
    }
}

/// The app over the game (1.10.0): a normal window without a frame, on top, made at the first press of its key. Hidden it does
/// nothing, and it goes away with the game.
struct Over {
    w: MainWindow,
    shown: bool,
    /// the aim training fills the screen, the site leaves a bit of the game to see
    aim: bool,
    since: std::time::Instant,
    /// the window that was in front before (Windows)
    before: isize,
}

struct MainWindow {
    window: Window,
    webview: WebView,
}

struct TrayParts {
    #[cfg(windows)]
    icon: TrayIcon,
    #[cfg(target_os = "linux")]
    icon: linuxtray::Tray,
    state: Arc<Mutex<TrayState>>,
}

/// What the menu's words depend on
#[derive(Clone)]
struct TrayState {
    paused: bool,
    /// the keys that put the app over the game
    over: String,
    /// "Version x: check for updates", "...: up to date" or "Update from ..."
    update: String,
}

impl TrayParts {
    fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
        let _ = self.icon.set_tooltip(
            #[cfg(windows)]
            Some(tray_tip(paused)),
            #[cfg(target_os = "linux")]
            &tray_tip(paused),
        );
        #[cfg(target_os = "linux")]
        self.icon.refresh();
    }
    fn set_update(&self, text: String) {
        self.state.lock().unwrap().update = text;
        #[cfg(target_os = "linux")]
        self.icon.refresh();
    }
}

struct App {
    s: Settings,
    shared: Arc<Mutex<Settings>>,
    ctx: WebContext,
    main: Option<MainWindow>,
    over: Option<Over>,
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
    /// KDE's own way to global keys (kdekeys.rs), and which ones it has now. The outer None: not looked yet
    #[cfg(target_os = "linux")]
    kde_keys: Option<Option<kdekeys::KdeKeys>>,
    #[cfg(target_os = "linux")]
    kde_on: Vec<Key>,
    /// the hotkeys that are registered now (RegisterHotKey on Windows, XGrabKey on Linux; no keyboard hook)
    hotkeys_on: Vec<(Key, global_hotkey::hotkey::HotKey)>,
    /// what was tried last, so a taken key is not tried again and again
    hotkey_tried: String,
    /// Last automatic ping test for the server status page (ping.rs, "Help the server status page").
    last_share: Option<std::time::Instant>,
    /// the last quiet "is running" in the game, or when the game was found
    reminded: Option<std::time::Instant>,
    /// pop-ups that came while the game was not in front: they wait for it
    held: Vec<Value>,
    /// a pop-up is running but out of sight, because the game is not in front
    toast_away: bool,
    /// the pop-up on the screen was asked for in the settings: it shows everywhere
    toast_anywhere: bool,
    /// how often in a row the game was not in front (UserEvent::Look)
    gone: u8,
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
    under(url, &site()) || under(url, SITE_OLD)
}

/// `over`: the page lies over the game and shows its way back
fn init_script(over: bool) -> String {
    format!(
        r#"(function () {{
  if (location.hostname !== "{host}" && location.origin !== "{old}") return;
  window.__FD_APP__ = {{ version: "{v}", os: "{os}", over: {over}, moves: {moves} }};
  window.__fdSend = function (m) {{ try {{ window.ipc.postMessage(JSON.stringify(m)); }} catch (e) {{}} }};
  var mark = function () {{ if (document.documentElement) document.documentElement.classList.add("inApp"); }};
  mark(); document.addEventListener("DOMContentLoaded", mark);
}})();"#,
        v = update::VERSION,
        os = os(),
        host = site_host(),
        old = SITE_OLD,
        moves = !only_old()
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
            // Wayland lets no window come back from minimized or to the front by itself (it only blinks in the taskbar);
            // one that is shown anew does
            #[cfg(target_os = "linux")]
            if std::env::var_os("WAYLAND_DISPLAY").is_some() && !m.window.is_focused() {
                m.window.set_visible(false);
            }
            m.window.set_visible(true);
            m.window.set_minimized(false);
            m.window.set_focus();
            if !path.is_empty() {
                let _ = m.webview.load_url(&format!("{}{path}", site()));
            }
            return;
        }
        let builder = WindowBuilder::new()
            .with_title(format!("FINALS-DATA {} {}", if cfg!(target_os = "linux") { "Linux Edition" } else { "for PC" }, update::VERSION))
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0 * overlay::desktop_scale(), 860.0 * overlay::desktop_scale()))
            .with_min_inner_size(tao::dpi::LogicalSize::new(400.0, 480.0))
            .with_window_icon(icon(64))
            .with_theme(Some(tao::window::Theme::Dark));
        self.main = self.site_window(target, builder, path, false);
    }

    /// A window with the site in it
    fn site_window(&mut self, target: &EventLoopWindowTarget<UserEvent>, window: WindowBuilder, path: &str, over: bool) -> Option<MainWindow> {
        let window = window.build(target).ok()?;
        let proxy = self.proxy.clone();
        let url = format!("{}{}", first_site(), if path.is_empty() { "/" } else { path });
        let builder = WebViewBuilder::new_with_web_context(&mut self.ctx)
            .with_url(url)
            .with_initialization_script(init_script(over))
            .with_autoplay(true)
            .with_background_color((15, 15, 18, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_navigation_handler(|url| {
                if under(&url, SITE_LIVE) && !only_old() && !moved_file().exists() {
                    let _ = std::fs::write(moved_file(), "");
                }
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
            builder.build_gtk(window.default_vbox()?)
        };
        webview.ok().map(|webview| MainWindow { window, webview })
    }

    /// The key for the app over the game: puts it there, takes it away, or switches between the site and the aim training
    fn over_key(&mut self, target: &EventLoopWindowTarget<UserEvent>, aim: bool) {
        if self.over.as_ref().is_some_and(|o| o.shown && o.aim == aim) {
            return self.over_hide();
        }
        if self.over.is_none() {
            let b = WindowBuilder::new()
                .with_title("FINALS-DATA over the game")
                .with_decorations(false)
                .with_always_on_top(true)
                .with_visible(false)
                .with_window_icon(icon(64))
                .with_theme(Some(tao::window::Theme::Dark));
            #[cfg(windows)]
            let b = {
                use tao::platform::windows::WindowBuilderExtWindows;
                b.with_skip_taskbar(true).with_undecorated_shadow(false)
            };
            #[cfg(target_os = "linux")]
            let b = {
                use tao::platform::unix::WindowBuilderExtUnix;
                b.with_skip_taskbar(true)
            };
            let Some(w) = self.site_window(target, b, if aim { "/aim/" } else { "/" }, true) else {
                log::log("the window over the game could not be made");
                return;
            };
            self.over = Some(Over { w, shown: false, aim, since: std::time::Instant::now(), before: 0 });
        } else if let Some(o) = &self.over
            && o.aim != aim
        {
            let _ = o.w.webview.load_url(&format!("{}{}", site(), if aim { "/aim/" } else { "/" }));
        }
        let Some(o) = &mut self.over else { return };
        if !o.shown {
            o.before = system::window_in_front();
        }
        o.aim = aim;
        let w = &o.w.window;
        let here = if o.shown { w.current_monitor() } else { overlay::game_monitor(w) };
        if let Some(m) = here.or_else(|| w.primary_monitor()).or_else(|| w.current_monitor()) {
            let (p, s) = (m.position(), m.size());
            let part = if aim { (1.0, 1.0) } else { (0.86, 0.9) };
            let (fw, fh) = (s.width as f64 * part.0, s.height as f64 * part.1);
            w.set_inner_size(tao::dpi::PhysicalSize::new(fw, fh));
            w.set_outer_position(tao::dpi::PhysicalPosition::new(p.x as f64 + (s.width as f64 - fw) / 2.0, p.y as f64 + (s.height as f64 - fh) / 2.0));
        }
        overlay::drawing(&o.w.webview, true);
        system::to_front(w);
        w.set_always_on_top(true);
        let _ = o.w.webview.focus();
        o.shown = true;
        o.since = std::time::Instant::now();
        log::log(if aim { "aim training over the game" } else { "app over the game" });
        self.over_tell();
        self.keep_looking();
        self.push_state();
    }

    /// Back to the game. The page is told first, so nothing in it goes on running.
    fn over_hide(&mut self) {
        self.over_away(true);
    }

    /// `game`: the game gets the focus back
    fn over_away(&mut self, game: bool) {
        let Some(o) = &mut self.over else { return };
        if !o.shown {
            return;
        }
        o.shown = false;
        o.since = std::time::Instant::now();
        o.w.window.set_visible(false);
        overlay::drawing(&o.w.webview, false);
        if game {
            system::give_back(o.before);
        }
        self.over_tell();
        if !self.game_running {
            self.over = None; // nothing to come back to: free its memory
            return;
        }
        // in the game it stays for a minute, so it is there at once when somebody looks twice. Then the game gets the memory
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(61));
            let _ = p.send_event(UserEvent::OverOld);
        });
    }

    /// The game is closed: the windows for it go, with their memory (graphics card included). They are made
    /// again when they are needed.
    fn free_windows(&mut self) {
        for o in [&mut self.toast, &mut self.panel] {
            if o.as_ref().is_some_and(|o| !o.visible()) {
                *o = None;
            }
        }
        self.over = None;
    }

    fn over_tell(&self) {
        if let Some(o) = &self.over {
            let _ = o.w.webview.evaluate_script(&format!("window.__fdApp && window.__fdApp.over && window.__fdApp.over({})", o.shown));
        }
    }

    /// Runs this in every open window with the site
    fn pages(&self, js: &str) {
        for w in self.main.iter().chain(self.over.as_ref().map(|o| &o.w)) {
            let _ = w.webview.evaluate_script(js);
        }
    }

    /// The "Game settings" tab as the file is now.
    fn push_game(&self, msg: &str, ok: bool) {
        if self.main.is_none() && self.over.is_none() {
            return;
        }
        let mut st = game_settings::state();
        st["msg"] = json!(msg);
        st["ok"] = json!(ok);
        self.pages(&format!("window.__fdApp && window.__fdApp.game && window.__fdApp.game({st})"));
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
        if self.main.is_some() || self.over.is_some() {
            self.pages(&format!("window.__fdApp && window.__fdApp.state && window.__fdApp.state({})", self.state()));
        }
    }

    /// 1.3.0: wakes the app when a timed pause ends (a thread that sleeps, no polling).
    /// A tray menu pick (custom menu on Windows, system menu on Linux)
    fn tray_action(&mut self, target: &EventLoopWindowTarget<UserEvent>, cf: &mut ControlFlow, a: TrayAction) {
        match a {
            TrayAction::Open => self.open_main(target, ""),
            TrayAction::Over => self.over_key(target, false),
            TrayAction::Settings => self.open_main(target, "/app/"),
            TrayAction::Play => start_game(),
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
                self.toast(target, &json!({"cls":"info","kicker":"FINALS-DATA","big":"","side":"Pop-ups paused",
                    "lines":["Pop-ups are paused for 1 hour, then they turn back on by themselves"],"league":"","sound":""}));
            }
            TrayAction::Servers => self.open_main(target, "/servers/"),
            TrayAction::Ping => self.open_main(target, "/app/ping/"),
            TrayAction::Game => self.open_main(target, "/app/game/"),
            TrayAction::Update => self.install_update(target),
            TrayAction::Exit => {
                #[cfg(target_os = "linux")]
                if let Some(Some(kde)) = &self.kde_keys {
                    self.kde_on.drain(..).for_each(|k| kde.drop_key(k.word()));
                }
                *cf = ControlFlow::Exit
            }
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
            t.set_paused(new.paused);
        }
        let look = new.auto_update && !self.s.auto_update;
        self.s = new;
        if look {
            self.check_update_now();
        }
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

    fn key_pressed(&mut self, target: &EventLoopWindowTarget<UserEvent>, k: Key) {
        match k {
            Key::Rank => {
                log::log("rank hotkey");
                let _ = self.watch_tx.send(watch::Cmd::ShowRankNow);
            }
            Key::Over => self.over_key(target, false),
            Key::Aim => self.over_key(target, true),
        }
    }

    fn sync_hotkey(&mut self) {
        let s = &self.s;
        let want = [(Key::Rank, s.hotkey, &s.hotkey_keys, "rank"), (Key::Over, s.over, &s.over_keys, "app over the game"), (Key::Aim, s.aim, &s.aim_keys, "aim training")]
            .into_iter().filter(|x| x.1).map(|x| (x.0, x.2.clone(), x.3)).collect::<Vec<_>>();
        let tried = format!("{want:?}");
        if tried == self.hotkey_tried {
            return;
        }
        if let Some(t) = &self.tray {
            t.state.lock().unwrap().over = want.iter().find(|x| x.0 == Key::Over).map(|x| x.1.clone()).unwrap_or_default();
        }
        #[cfg(target_os = "linux")]
        let want = {
            let p = Mutex::new(self.proxy.clone());
            let kde = self.kde_keys.get_or_insert_with(|| {
                let k = kdekeys::KdeKeys::start(move |word| {
                    if let Some(key) = Key::ALL.into_iter().find(|k| k.word() == word) {
                        let _ = p.lock().unwrap().send_event(UserEvent::KdeKey(key));
                    }
                });
                log::log(if k.is_some() { "keys: from KDE, they work everywhere" } else { "keys: from the X server" });
                k
            });
            if let Some(kde) = kde {
                for old in self.kde_on.drain(..) {
                    kde.drop_key(old.word());
                }
                let mut rest = vec![];
                for (key, keys, name) in want {
                    match settings::hotkey(&keys).as_ref().and_then(kdekeys::qt_key) {
                        Some(n) if kde.set(key.word(), &format!("Shows: {name}"), n) => self.kde_on.push(key),
                        Some(_) => {
                            log::log(format!("hotkey {keys}: KDE did not give it"));
                            self.update_msg = format!("{keys} is taken already, so the key for \"{name}\" is off. Pick other keys in the settings.");
                        }
                        None => rest.push((key, keys, name)),
                    }
                }
                if rest.is_empty() {
                    self.hotkey_tried = tried;
                    return;
                }
                rest
            } else {
                want
            }
        };
        if self.hotkeys.is_none() {
            match global_hotkey::GlobalHotKeyManager::new() {
                Ok(m) => self.hotkeys = Some(m),
                Err(e) => {
                    log::log(format!("hotkey not available: {e}"));
                    return;
                }
            }
        }
        let Some(m) = &self.hotkeys else { return };
        for (_, old) in self.hotkeys_on.drain(..) {
            let _ = m.unregister(old);
        }
        self.hotkey_tried = tried;
        for (key, keys, name) in want {
            let Some(k) = settings::hotkey(&keys) else { continue };
            match m.register(k) {
                Ok(()) => self.hotkeys_on.push((key, k)),
                Err(e) => {
                    log::log(format!("hotkey {keys}: {e}"));
                    self.update_msg = format!("{keys} is taken already, so the key for \"{name}\" is off. Pick other keys in the settings.");
                }
            }
        }
    }

    fn ensure_overlay(&mut self, target: &EventLoopWindowTarget<UserEvent>, kind: overlay::Kind) {
        let slot = if kind == overlay::Kind::Toast { &self.toast } else { &self.panel };
        if slot.is_some() {
            return;
        }
        let near = if kind == overlay::Kind::Toast { &self.panel } else { &self.toast }.as_ref().map(|o| &o.webview);
        match overlay::create(target, &mut self.ctx, kind, &self.s, self.proxy.clone(), near) {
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

    /// Everything over the game belongs to the game: while another program is in front, pop-ups wait
    fn toast(&mut self, target: &EventLoopWindowTarget<UserEvent>, t: &Value) {
        if self.game_running && !self.in_front() {
            self.held.push(t.clone());
            if self.held.len() > 3 {
                self.held.remove(0);
            }
            return self.keep_looking();
        }
        self.toast_now(target, t, false);
    }

    /// The game, or the app over it
    fn in_front(&self) -> bool {
        system::game_has_focus() || system::game_pid().is_some_and(system::game_in_front) || self.over.as_ref().is_some_and(|o| o.shown && o.w.window.is_focused())
    }

    /// Asks again in a quarter of a second, as long as something of ours is on the screen or waits
    fn keep_looking(&self) {
        static ASKED: AtomicBool = AtomicBool::new(false);
        if ASKED.swap(true, Ordering::Relaxed) {
            return;
        }
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            ASKED.store(false, Ordering::Relaxed);
            let _ = p.send_event(UserEvent::Look);
        });
    }

    fn look(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        let shown = |o: &Option<overlay::Overlay>| o.as_ref().is_some_and(|o| o.visible());
        let over = self.over.as_ref().is_some_and(|o| o.shown);
        if !self.game_running {
            self.held.clear(); // the match is over and nobody looks at the game
            self.toast_away = false;
            return;
        }
        if !(shown(&self.toast) || shown(&self.panel) || over || self.toast_away || !self.held.is_empty()) {
            return;
        }
        if self.in_front() {
            self.gone = 0;
            let s = self.s.clone();
            if std::mem::take(&mut self.toast_away) && let Some(o) = &mut self.toast {
                o.back(&s);
            }
            for t in std::mem::take(&mut self.held) {
                self.toast_now(target, &t, false);
            }
        } else {
            // twice in a row: between two windows there is a moment without any
            self.gone = self.gone.saturating_add(1);
            if self.gone >= 2 {
                if !self.toast_anywhere && let Some(o) = self.toast.as_mut().filter(|o| o.visible()) {
                    o.away();
                    self.toast_away = true;
                }
                if !self.toast_anywhere && let Some(o) = self.panel.as_mut().filter(|o| o.visible()) {
                    o.hide();
                }
                if self.over.as_ref().is_some_and(|o| o.shown && o.since.elapsed() > Duration::from_millis(1500)) {
                    self.over_away(false); // somebody went on to another program: it stays in front
                }
            }
        }
        self.keep_looking();
    }

    fn toast_now(&mut self, target: &EventLoopWindowTarget<UserEvent>, t: &Value, anywhere: bool) {
        self.toast_anywhere = anywhere;
        self.toast_away = false;
        self.keep_looking();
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
        lines.push(if self.s.auto_update { "Installs by itself when the app window and the game are closed, or click Update in the tray menu" } else { "Click Update in the tray menu or in the app's settings to install it" }.to_string());
        self.toast(target, &json!({"cls":"info","kicker":"FINALS-DATA UPDATE","big":"","side":format!("Version {} is ready", u.version),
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
            self.toast(target, &json!({"cls":"info","kicker":"FINALS-DATA UPDATE","big":"","side":"The update did not work",
                "lines":[e, "Try again from the tray menu, or download the app again from the site"],"league":"","sound":""}));
            self.push_state();
        }
    }

    /// Installs a waiting update by itself when nobody is using the app: only in the tray and THE FINALS closed.
    fn install_when_idle(&mut self) {
        if let Some(u) = self.update.clone()
            && self.s.auto_update && self.main.is_none() && !self.game_running && system::game_pid().is_none()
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
                "drop" => self.toast_now(target, &json!({"cls":"down","kicker":"RANKED","big":"#2,140","side":"down 160 places","from":1980,
                    "lines":["-312 RS, now 40,908","Down to Diamond 3"],"league":"diamond-3","sound":"down"}), true),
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
                    self.toast_anywhere = true;
                    self.keep_looking();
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
                _ => self.toast_now(target, &json!({"cls":"up","kicker":"RANKED","big":"#1,980","side":"up 160 places","from":2140,
                    "lines":["+312 RS, now 41,220","Promoted to Diamond 2"],"league":"diamond-2","sound":"up"}), true),
            },
            "check" => {
                let _ = self.watch_tx.send(watch::Cmd::CheckNow);
            }
            "ping" => {
                // region ping test (ping.rs): a few seconds on its own thread, one test at a time
                self.start_ping(false);
            }
            "checkupdate" => self.check_update_now(),
            "play" => start_game(),
            "resetsession" => {
                let _ = self.watch_tx.send(watch::Cmd::ResetSession);
            }
            "game" => {
                // the "Game settings" tab: THE FINALS' own menu settings file
                let op = v["op"].as_str().unwrap_or("get");
                if op.starts_with("keys_") {
                    let r = keybinds::act(op, v["name"].as_str().unwrap_or(""), game_settings::running());
                    let ok = r.is_ok();
                    self.push_game(&r.unwrap_or_else(|e| e), ok);
                    return;
                }
                let result: Result<Option<bool>, String> = match op {
                    "save" => v["values"].as_object().ok_or("nothing to save".to_string()).and_then(game_settings::save_values).map(Some),
                    "lock" => game_settings::lock(v["on"].as_bool().unwrap_or(false)).map(|_| None),
                    "savemine" => game_settings::save_mine().map(|_| None),
                    "applymine" => game_settings::apply_mine().map(Some),
                    "undo" => game_settings::undo().map(Some),
                    "open" => {
                        game_settings::open_folder();
                        Ok(None)
                    }
                    "amd" => game_settings::open_amd().map(|_| None),
                    _ => Ok(None),
                };
                let msg = match (op, &result) {
                    (_, Err(e)) => e.clone(),
                    ("save" | "applymine" | "undo", Ok(Some(true))) => "Saved. The game is running, so the file is locked until it closes; the new values apply on its next start.".into(),
                    ("save" | "applymine" | "undo", Ok(_)) => "Saved. The new values apply the next time THE FINALS starts.".into(),
                    ("savemine", Ok(_)) => "Saved as your settings. Put them back any time, for example after a patch resets them.".into(),
                    ("lock", Ok(_)) => if v["on"].as_bool() == Some(true) { "Locked: these values stay. If the game changes them anyway, they are put back when it closes.".into() } else { "Unlocked: the game saves its menu changes again.".into() },
                    _ => String::new(),
                };
                self.push_game(&msg, result.is_ok());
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
            "overclose" => self.over_hide(),
            // test builds (tools/over-check.sh): the key for the app over the game, and a pop-up as the game brings it
            #[cfg(debug_assertions)]
            "overkey" => self.over_key(target, false),
            #[cfg(debug_assertions)]
            "gametoast" => self.toast(target, &json!({"cls":"up","kicker":"RANKED","big":"#1,980","side":"up","lines":[],"league":"","sound":""})),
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
    if args.iter().any(|a| a == "--read-test") {
        // no window: what the scoreboard reader sees in the window in front, 6 seconds from now (cloud check)
        system::menu_entry();
        std::thread::sleep(Duration::from_secs(6));
        println!("{:?}", scan::read_screen());
        return;
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() && std::path::Path::new("/proc/driver/nvidia").exists() {
        // WebKitGTK shows blank windows on some NVIDIA drivers without this
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }

    // Wayland lets no window choose its place or stay above a fullscreen game. Through Xwayland it can, so the
    // pop-ups work there (only our own windows; programs started from here keep their Wayland).
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("GDK_BACKEND").is_none() && linuxtray::x_server() {
        gtk::gdk::set_allowed_backends("x11");
    }

    // the window's name for the taskbar: KDE and the others find the menu entry by it (StartupWMClass=FinalsData). Without it
    // GTK takes the file's name, no entry fits, and a pinned icon turns into a broken one when the app closes
    #[cfg(target_os = "linux")]
    gtk::glib::set_prgname(Some("FinalsData"));
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "linux")]
    gtk::gdk::set_program_class("FinalsData");
    let proxy = event_loop.create_proxy();
    let just_updated = args.iter().any(|a| a == "--updated");
    if !single_instance(proxy.clone(), just_updated) {
        return;
    }
    update::cleanup_old();
    look_for_the_new_address();
    // updates first: a new version installs before any window opens (a second or two). Slow or no internet: the app
    // opens after a few seconds anyway and tries again in the background.
    if !just_updated && Settings::load().auto_update && !system::playing_or_streaming() {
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

    // a new PC has nothing to bring over
    if !settings::data_dir().join("webview").exists() {
        let _ = std::fs::create_dir_all(settings::data_dir());
        let _ = std::fs::write(moved_file(), "");
    }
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
        let (p, sh) = (proxy.clone(), shared.clone());
        std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(120));
                let mut first = true;
                loop {
                    // switched off: not even a look
                    if sh.lock().is_ok_and(|s| s.auto_update)
                        && !system::playing_or_streaming() // "Check for updates" in the settings still works then
                        && let Ok(u) = update::check()
                    {
                        let _ = p.send_event(UserEvent::Update(u, first));
                    }
                    first = false;
                    // version.json is tiny; every 30 minutes means a new version is noticed the same session
                    std::thread::sleep(Duration::from_secs(30 * 60));
                }
            })
            .ok();
    }
    #[cfg(windows)]
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Tray(e)); }));
    }

    let first_run = s.player.is_empty();
    let mut app = App {
        s,
        shared,
        ctx: WebContext::new(Some(settings::data_dir().join("webview"))),
        main: None,
        over: None,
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
        reminded: None,
        held: vec![],
        toast_away: false,
        toast_anywhere: false,
        gone: 0,
        hotkeys: None,
        #[cfg(target_os = "linux")]
        kde_keys: None,
        #[cfg(target_os = "linux")]
        kde_on: vec![],
        hotkeys_on: vec![],
        hotkey_tried: String::new(),
    };

    event_loop.run(move |event, target, cf| {
        *cf = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                log::log(format!("FINALS-DATA {} started", update::VERSION));
                app.tray = make_tray(app.s.paused, &app.proxy);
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
                            let _ = p.send_event(UserEvent::Hotkey(e.id));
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
                        app.toast(target, &json!({"cls":"up","kicker":"FINALS-DATA UPDATED","big":"","side":format!("Now on version {ver}"),
                            "lines":lines,"league":"","sound":""}));
                    }
                if !start_hidden || app.tray.is_none() {
                    #[cfg(debug_assertions)]
                    let start = std::env::var("FD_PATH").unwrap_or_else(|_| if first_run { "/app/".into() } else { String::new() });
                    #[cfg(not(debug_assertions))]
                    let start = if first_run { "/app/".to_string() } else { String::new() };
                    app.open_main(target, &start);
                }
                // test builds: FD_SCRIPT=file, a line each: how many ms to wait, then a message as the site sends it
                #[cfg(debug_assertions)]
                if let Some(t) = std::env::var_os("FD_SCRIPT").and_then(|f| std::fs::read_to_string(f).ok()) {
                    let p = app.proxy.clone();
                    std::thread::spawn(move || {
                        for (ms, m) in t.lines().filter_map(|l| l.split_once(' ')) {
                            std::thread::sleep(Duration::from_millis(ms.parse().unwrap_or(0)));
                            let _ = p.send_event(UserEvent::SiteIpc(m.into()));
                        }
                    });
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
            // a click on the game next to it (or Alt+Tab): away with it. The first moment is only the windows changing places
            Event::WindowEvent { event: WindowEvent::Focused(false), window_id, .. } => {
                if app.over.as_ref().is_some_and(|o| o.shown && o.w.window.id() == window_id && o.since.elapsed() > Duration::from_millis(700)) {
                    let p = app.proxy.clone();
                    std::thread::spawn(move || {
                        for _ in 0..12 {   // the desktop says a moment later who has the focus now
                            std::thread::sleep(Duration::from_millis(50));
                            if system::game_has_focus() {
                                let _ = p.send_event(UserEvent::OverLeft);
                                return;
                            }
                        }
                    });
                }
            }
            // minimized (Windows reports it as a size of nothing): its graphics memory is free until it comes back
            Event::WindowEvent { event: WindowEvent::Resized(size), window_id, .. } => {
                if let Some(m) = app.main.as_ref().filter(|m| m.window.id() == window_id) {
                    overlay::drawing(&m.webview, size.width > 0 && size.height > 0);
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if app.over.as_ref().is_some_and(|o| o.w.window.id() == window_id) {
                    app.over_hide();
                }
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
                app.pages(&format!("window.__fdApp && window.__fdApp.ping && window.__fdApp.ping({r})"));
            }
            Event::UserEvent(UserEvent::Look) => app.look(target),
            Event::UserEvent(UserEvent::OverOld) => {
                if app.over.as_ref().is_some_and(|o| !o.shown && o.since.elapsed() >= Duration::from_secs(60)) {
                    app.over = None;
                }
            }
            Event::UserEvent(UserEvent::OverlayIdle(kind)) => {
                if kind == overlay::Kind::Toast {
                    app.toast_away = false;
                    app.toast_anywhere = false;
                }
                let playing = app.game_running;
                let o = if kind == overlay::Kind::Toast { &mut app.toast } else { &mut app.panel };
                if let Some(w) = o {
                    w.hide();
                    if !playing {
                        *o = None; // every window is a small browser of its own: without a game its memory is free again at once
                    }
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
                let was_running = app.game_running;
                let closed_now = was_running && !running;
                // "Help the server status page": one quiet test every 10 minutes while THE FINALS runs
                if running && app.s.share_ping && app.last_share.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(600)) {
                    app.start_ping(true);
                }
                app.game_running = running;
                // the quiet sign of life, only while the game is in front
                if !running {
                    app.reminded = None;
                } else if app.reminded.get_or_insert_with(std::time::Instant::now).elapsed() >= std::time::Duration::from_secs(app.s.remind_min as u64 * 60)
                    && app.s.remind && !app.s.paused
                    && system::game_pid().is_some_and(system::game_in_front)
                {
                    app.reminded = Some(std::time::Instant::now());
                    let more = if app.s.scanner { "Hold Tab for lobby ranks" } else { "" };
                    app.toast(target, &json!({"cls": "mini", "kicker": "", "big": "", "side": "FINALS-DATA is running", "lines": if more.is_empty() { vec![] } else { vec![more] }, "league": "", "sound": ""}));
                }
                app.status = st;
                app.push_state();
                if closed_now {
                    app.free_windows();
                    app.install_when_idle();
                }
                if closed_now && app.announce_later {
                    app.announce_update(target);
                }
                let restored = !running && game_settings::guard();
                if restored {
                    log::log("game settings: the game had changed the file, your values are back");
                }
                // the open settings page: whether the game runs, and the lock, as they are now
                if restored || running != was_running {
                    app.push_game(if restored { "The game had changed the file. Your values are back." } else { "" }, true);
                }
            }
            Event::UserEvent(UserEvent::Scan(scan::ScanOut::Panel(p))) => {
                app.scan_note.clear();
                app.ensure_overlay(target, overlay::Kind::Panel);
                let s = app.s.clone();
                if let Some(o) = &mut app.panel {
                    o.panel(&p, &s, true);
                }
                app.keep_looking();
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
                        t.set_update(format!("Update from {} to {}", update::VERSION, info.version));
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
                        // the player asked: install right away. Who updates by hand sees first what it is, and clicks once more
                        if let Some(t) = &app.tray {
                            t.set_update(format!("Update from {} to {}", update::VERSION, info.version));
                        }
                        app.update = Some(info);
                        if app.s.auto_update {
                            app.install_update(target); // returns only if it failed (it says why)
                        } else {
                            app.update_msg.clear();
                            app.push_state();
                            app.announce_update(target);
                        }
                    }
                    Ok(None) => {
                        if let Some(t) = &app.tray {
                            t.set_update(format!("Version {}: up to date", update::VERSION));
                        }
                        app.update_msg = format!("You have the newest version ({}).", update::VERSION);
                        app.toast(target, &json!({"cls":"info","kicker":"FINALS-DATA","big":"","side":"Up to date",
                            "lines":[format!("You have the newest version, {}", update::VERSION)],"league":"","sound":""}));
                    }
                    Err(e) => {
                        log::log(format!("update check failed: {e}"));
                        app.update_msg = format!("Could not check for updates: {e}");
                        app.toast(target, &json!({"cls":"info","kicker":"FINALS-DATA UPDATE","big":"","side":"Could not check for updates",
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
            Event::UserEvent(UserEvent::OverLeft) => {
                if app.over.as_ref().is_some_and(|o| !o.w.window.is_focused()) {
                    app.over_hide();
                }
            }
            Event::UserEvent(UserEvent::Hotkey(id)) => {
                if let Some(k) = app.hotkeys_on.iter().find(|(_, k)| k.id() == id).map(|x| x.0) {
                    app.key_pressed(target, k);
                }
            }
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::KdeKey(k)) => app.key_pressed(target, k),
            #[cfg(windows)]
            Event::UserEvent(UserEvent::Tray(e)) => {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    app.open_main(target, "");
                }
                // the custom menu (same look as Floppa StreamChat's and Floppa Studio's) at the mouse
                if let TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, position, .. } = e {
                    if let Some(t) = &app.tray {
                        let list = tray_items(&t.state.lock().unwrap());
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
            _ => {}
        }
    });
}

/// Asks Steam to start the game, the same as its Play button. Steam does everything else (updates, Proton, anti-cheat).
fn start_game() {
    if system::game_pid().is_some() {
        log::log("start: the game runs already");
        return;
    }
    log::log("start: asked Steam to start the game");
    system::open_url("steam://rungameid/2073850");
}

/// The tray menu: the app first, Check for updates and Exit at the bottom, like Floppa StreamChat and Floppa Studio
/// (a line keeps Update apart from Pause, they used to sit next to each other and got mixed up)
fn tray_items(t: &TrayState) -> Vec<(traymenu::Item, TrayAction)> {
    let it = |label: String, line_above: bool, a: TrayAction| (traymenu::Item { label, line_above }, a);
    vec![
        it("Open FINALS-DATA".into(), false, TrayAction::Open),
        it("Start THE FINALS".into(), false, TrayAction::Play),
        it(if t.over.is_empty() { "Open over the game".into() } else { format!("Open over the game ({})", t.over) }, false, TrayAction::Over),
        it("Overlay settings".into(), false, TrayAction::Settings),
        it("Show my rank now".into(), false, TrayAction::ShowRank),
        it("Server status".into(), true, TrayAction::Servers),
        it("Ping test".into(), false, TrayAction::Ping),
        it("Game settings".into(), false, TrayAction::Game),
        // no check marks in the custom menu: the item says what it does
        it(if t.paused { "Turn pop-ups back on".into() } else { "Pause pop-ups".into() }, true, TrayAction::Pause(!t.paused)),
        it("Pause pop-ups for 1 hour".into(), false, TrayAction::PauseHour),
        it(t.update.clone(), true, TrayAction::Update),
        it("Exit".into(), false, TrayAction::Exit),
    ]
}

/// The tray icon's text: the version, and whether pop-ups are paused (easy to miss otherwise).
fn tray_tip(paused: bool) -> String {
    if paused {
        format!("FINALS-DATA {}: pop-ups paused", update::VERSION)
    } else {
        format!("FINALS-DATA {}", update::VERSION)
    }
}

fn make_tray(paused: bool, proxy: &tao::event_loop::EventLoopProxy<UserEvent>) -> Option<TrayParts> {
    let state = Arc::new(Mutex::new(TrayState { paused, over: String::new(), update: format!("Version {}: check for updates", update::VERSION) }));
    let rgba = include_bytes!("../assets/icon/icon32.rgba").to_vec();
    // no system menu: a right click opens the custom one (traymenu.rs)
    #[cfg(windows)]
    let icon = {
        let _ = proxy;
        let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).ok()?;
        TrayIconBuilder::new().with_tooltip(tray_tip(paused)).with_icon(icon).build().ok()?
    };
    // the desktop draws the menu itself (linuxtray.rs)
    #[cfg(target_os = "linux")]
    let icon = {
        let (s1, s2) = (state.clone(), state.clone());
        let p = Mutex::new(proxy.clone());
        let list = move || tray_items(&s1.lock().unwrap()).into_iter().map(|x| x.0).collect();
        linuxtray::start("finals-data", &tray_tip(paused), rgba, 32, 32, Arc::new(list), Arc::new(move |c| {
            let a = match c {
                linuxtray::Click::Left => Some(TrayAction::Open),
                linuxtray::Click::Item(i) => tray_items(&s2.lock().unwrap()).get(i).map(|x| x.1),
            };
            if let Some(a) = a {
                let _ = p.lock().unwrap().send_event(UserEvent::TrayPick(a));
                if matches!(a, TrayAction::Exit) {
                    // Exit always works, even if the app itself hangs
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                        log::log("exit: the app did not answer, ended anyway");
                        std::process::exit(0);
                    });
                }
            }
        }))?
    };
    Some(TrayParts { icon, state })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_pages() {
        for ok in ["https://finals-data.app", "https://finals-data.app/", "https://finals-data.app/me/?a=1", "https://finals-data.app#x", "https://thefinals-data.pages.dev/"] {
            assert!(from_site(ok), "{ok}");
        }
        for no in ["https://finals-data.app.evil.com/", "https://finals-data.apps/", "http://finals-data.app/", "https://finals-data.app@evil.com/", "https://x.finals-data.app/", "https://evil.com/https://finals-data.app/"] {
            assert!(!from_site(no), "{no}");
        }
    }
}
