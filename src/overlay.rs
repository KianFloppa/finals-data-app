//! The pop-ups on top of the game: a small see-through window that never takes focus, ignores the
//! mouse (clicks go to whatever is below it), stays on top and is hidden whenever nothing is showing.
//! It is its own window, drawn by the system like any other app; it never touches the game.
//! Works over "Windowed Fullscreen" (borderless). Some games in exclusive fullscreen hide every overlay.

use base64::Engine;
use serde_json::{Value, json};
use tao::dpi::{PhysicalPosition, PhysicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::window::{Window, WindowBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

use crate::UserEvent;
use crate::settings::Settings;

/// How far above the screen's bottom edge a bottom panel ends (clear of the health bar), in screen pixels at 100%.
pub const PANEL_BOTTOM: f64 = 110.0;

/// Where the app's own windows are on the screen while they show (screen pixels: x, y, width, height), so the
/// scoreboard reader blanks them out of its picture and never reads its own panel or pop-ups.
pub static OWN_RECTS: std::sync::Mutex<[Option<(i32, i32, i32, i32)>; 2]> = std::sync::Mutex::new([None, None]);

fn slot(kind: Kind) -> usize {
    if kind == Kind::Toast { 0 } else { 1 }
}

/// The lobby ranks panel is on screen (the scoreboard reader waits until it is gone, so it never reads it).
pub static PANEL_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Toast,
    Panel,
}

pub struct Overlay {
    pub kind: Kind,
    pub window: Window,
    pub webview: WebView,
    pub visible: bool,
}

fn data(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

macro_rules! league {
    ($($n:literal),*) => { vec![$(($n, &include_bytes!(concat!("../assets/leagues/", $n, ".webp"))[..])),*] };
}

/// The built-in sound files (for the stream overlay's banner).
pub fn sound_bytes(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "rhea" => include_bytes!("../assets/sounds/rhea.ogg"),
        "carme" => include_bytes!("../assets/sounds/carme.ogg"),
        "tethys" => include_bytes!("../assets/sounds/tethys.ogg"),
        "europa" => include_bytes!("../assets/sounds/europa.ogg"),
        "ariel" => include_bytes!("../assets/sounds/ariel.ogg"),
        "ceres" => include_bytes!("../assets/sounds/ceres.ogg"),
        "titan" => include_bytes!("../assets/sounds/titan.ogg"),
        "iapetus" => include_bytes!("../assets/sounds/iapetus.ogg"),
        "salacia" => include_bytes!("../assets/sounds/salacia.ogg"),
        _ => return None,
    })
}

pub fn html() -> String {
    let leagues = league!(
        "bronze-4", "bronze-3", "bronze-2", "bronze-1", "silver-4", "silver-3", "silver-2", "silver-1", "gold-4", "gold-3",
        "gold-2", "gold-1", "platinum-4", "platinum-3", "platinum-2", "platinum-1", "diamond-4", "diamond-3", "diamond-2",
        "diamond-1", "ruby"
    );
    let sounds: Vec<(&str, &[u8])> = vec![
        ("rhea", include_bytes!("../assets/sounds/rhea.ogg")),
        ("carme", include_bytes!("../assets/sounds/carme.ogg")),
        ("tethys", include_bytes!("../assets/sounds/tethys.ogg")),
        ("europa", include_bytes!("../assets/sounds/europa.ogg")),
        ("ariel", include_bytes!("../assets/sounds/ariel.ogg")),
        ("ceres", include_bytes!("../assets/sounds/ceres.ogg")),
        ("titan", include_bytes!("../assets/sounds/titan.ogg")),
        ("iapetus", include_bytes!("../assets/sounds/iapetus.ogg")),
        ("salacia", include_bytes!("../assets/sounds/salacia.ogg")),
    ];
    let l: serde_json::Map<String, Value> = leagues.iter().map(|(k, b)| (k.to_string(), json!(data("image/webp", b)))).collect();
    let s: serde_json::Map<String, Value> = sounds.iter().map(|(k, b)| (k.to_string(), json!(data("audio/ogg", b)))).collect();
    include_str!("../assets/overlay.html")
        .replace("%%FONT_B%%", &data("font/woff2", include_bytes!("../assets/fonts/barlow-condensed-latin-800-normal.woff2")))
        .replace("%%FONT_I6%%", &data("font/woff2", include_bytes!("../assets/fonts/inter-latin-600-normal.woff2")))
        .replace("%%FONT_I4%%", &data("font/woff2", include_bytes!("../assets/fonts/inter-latin-400-normal.woff2")))
        .replace("%%LEAGUES%%", &Value::Object(l).to_string())
        .replace("%%SOUNDS%%", &Value::Object(s).to_string())
}

/// Size of the overlay window in logical pixels (room for three pop-ups, or the scoreboard panel).
fn logical_size(kind: Kind, s: &Settings) -> (f64, f64) {
    match kind {
        Kind::Toast => (470.0 * s.scale as f64 / 100.0, 400.0 * s.scale as f64 / 100.0),
        Kind::Panel => (390.0 * s.scan_scale as f64 / 100.0, 760.0 * s.scan_scale as f64 / 100.0),
    }
}

/// `near`: the other pop-up window, if there is one. On Linux both then live in one web process, so the second one costs no browser and
/// no connection to the graphics card of its own. On Windows all windows share that anyway
pub fn create(
    target: &EventLoopWindowTarget<UserEvent>, ctx: &mut WebContext, kind: Kind, s: &Settings,
    proxy: tao::event_loop::EventLoopProxy<UserEvent>, near: Option<&WebView>,
) -> Result<Overlay, String> {
    let mut wb = WindowBuilder::new()
        .with_title(if kind == Kind::Toast { "FINALS-DATA overlay" } else { "FINALS-DATA scoreboard" })
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top(true)
        // Linux: GTK never makes a window smaller that isn't resizable, so with a smaller size it stood half off the screen. Nobody can
        // pull at it either way: it has no border and takes no mouse
        .with_resizable(cfg!(target_os = "linux"))
        .with_focused(false)
        .with_focusable(false)
        .with_visible(false)
        .with_inner_size(tao::dpi::LogicalSize::new(logical_size(kind, s).0, logical_size(kind, s).1));
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        wb = wb.with_skip_taskbar(true).with_undecorated_shadow(false);
    }
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowBuilderExtUnix;
        wb = wb.with_skip_taskbar(true).with_rgba_visual(true).with_app_paintable(true);
    }
    let window = wb.build(target).map_err(|e| e.to_string())?;
    // Set before the window is first shown.
    #[cfg(target_os = "linux")]
    self_placed(&window);
    // Windows: click-through right away. Linux: only once the window exists on screen (see show_no_focus),
    // GTK has nothing to apply it to before that.
    #[cfg(windows)]
    let _ = window.set_ignore_cursor_events(true);
    let builder = WebViewBuilder::new_with_web_context(ctx)
        .with_html(html())
        .with_transparent(true)
        .with_autoplay(true)
        .with_focused(false)
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .with_navigation_handler(|url| url.starts_with("about:") || url.starts_with("data:"))
        .with_ipc_handler(move |req| {
            if req.body() == "idle" {
                let _ = proxy.send_event(UserEvent::OverlayIdle(kind));
            }
        });
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_default_context_menus(false).with_browser_accelerator_keys(false)
    };
    #[cfg(not(target_os = "linux"))]
    let webview = {
        let _ = near;
        builder.build(&window).map_err(|e| e.to_string())?
    };
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        // The page draws the way WebKit wants it. Never HardwareAccelerationPolicy::Never here: with WebKitGTK 2.54 a see-through page then
        // stays empty (1.15.0, tools/arch-check.sh shows it)
        use wry::WebViewExtUnix;
        let builder = if let Some(w) = near { builder.with_related_view(w.webview()) } else { builder };
        builder.build_gtk(window.default_vbox().ok_or("no gtk box")?).map_err(|e| e.to_string())?
    };
    drawing(&webview, false);
    let o = Overlay { kind, window, webview, visible: false };
    o.load_custom_sounds();
    Ok(o)
}

/// The window places itself and the window manager leaves it alone: no jump through the middle of the screen, no
/// focus, no taskbar button, and above a fullscreen game (X11 "override redirect", like a tooltip).
#[cfg(target_os = "linux")]
fn self_placed(window: &tao::window::Window) {
    use gtk::prelude::{GtkWindowExt as _, WidgetExt as _};
    use tao::platform::unix::WindowExtUnix as _;
    let w = window.gtk_window();
    w.set_type_hint(gtk::gdk::WindowTypeHint::Notification);
    w.realize();
    if let Some(g) = w.window() {
        g.set_override_redirect(true);
    }
}

/// How much larger the desktop wants everything (1.25 at 125%). GTK only knows whole steps through Xwayland and gets
/// the rest as a text size: the web page grows by it on its own, a window does not, so its content was cut off.
/// Windows: already in the window's own scale.
pub fn desktop_scale() -> f64 {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::GtkSettingsExt as _;
        let dpi = gtk::Settings::default().map_or(0, |s| s.gtk_xft_dpi());
        if dpi > 0 { (dpi as f64 / 1024.0 / 96.0).clamp(1.0, 3.0) } else { 1.0 }
    }
    #[cfg(not(target_os = "linux"))]
    1.0
}

/// Plays a pop-up sound with the system's own player. False: there is none (or Windows), the page plays it.
#[cfg(target_os = "linux")]
fn play_direct(name: &str, volume: u32) -> bool {
    let bytes = match name {
        "none" | "" => return true,
        "custom_up" | "custom_down" => {
            let Some(data) = crate::settings::custom_sound(&name["custom_".len()..]) else { return true };
            base64::engine::general_purpose::STANDARD.decode(data.rsplit(',').next().unwrap_or("")).unwrap_or_default()
        }
        _ => match sound_bytes(name) {
            Some(b) => b.to_vec(),
            None => return true,
        },
    };
    let file = crate::settings::config_dir().join("sound-now");
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let v = volume.min(100) as f64 / 100.0;
    for (player, arg) in [("pw-play", format!("--volume={v:.2}")), ("paplay", format!("--volume={}", (v * 65536.0) as u32))] {
        let quiet = std::process::Stdio::null;
        if let Ok(mut c) = std::process::Command::new(player).arg(arg).arg(&file).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn() {
            std::thread::spawn(move || c.wait());
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn play_direct(_name: &str, _volume: u32) -> bool {
    false
}

/// The screen THE FINALS is on (with several screens, "main" is not always the one you play on). Linux only; Windows: None.
pub fn game_monitor(window: &tao::window::Window) -> Option<tao::monitor::MonitorHandle> {
    let (x, y, w, h) = crate::system::game_window()?;
    let (cx, cy) = (x + w / 2, y + h / 2);
    window.available_monitors().find(|m| {
        let (p, s) = (m.position(), m.size());
        cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
    })
}

/// x, y, width and height of a window of this size on this screen (x, y, width, height). It always stays inside: a size that has no
/// room there gets as much as there is.
fn place_on(kind: Kind, s: &Settings, [mx, my, mw, mh]: [f64; 4], (w, h): (f64, f64), sf: f64) -> [f64; 4] {
    let pad = 6.0 * sf;
    let pos = if kind == Kind::Toast { s.corner.as_str() } else { s.scan_pos.as_str() };
    // bottom: pop-ups above the taskbar's place, the panel above the health bar (the scoreboard ends above it)
    let below = if !pos.starts_with("bottom") { pad } else if kind == Kind::Toast { 60.0 * sf } else { PANEL_BOTTOM * sf };
    let (w, h) = (w.min(mw - 2.0 * pad).round(), h.min(mh - pad - below).round());
    // pop-ups stand on the right when nothing else is said, the panel on the left
    let right = pos.contains("right") || (kind == Kind::Toast && !pos.contains("left") && !pos.contains("center"));
    let x = if right { mx + mw - w - pad } else if pos.contains("center") { mx + (mw - w) / 2.0 } else { mx + pad };
    let y = if pos.starts_with("bottom") {
        my + mh - h - below
    } else if pos.starts_with("top") || kind == Kind::Toast {
        my + pad
    } else {
        my + (mh - h) / 2.0
    };
    [x.round(), y.round(), w, h]
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Every size in every place on every usual screen: the whole window is on it
    #[test]
    fn never_off_the_screen() {
        for (kind, places) in [(Kind::Toast, &["top-right", "top-left", "top-center", "bottom-right", "bottom-left"][..]),
            (Kind::Panel, &["bottom-left", "top-left", "left", "bottom-right", "top-right", "right", "bottom-center"][..])] {
            for place in places {
                for [mx, my, mw, mh] in [[0.0, 0.0, 1280.0, 720.0], [1920.0, -200.0, 1920.0, 1080.0], [0.0, 0.0, 2560.0, 1440.0], [0.0, 0.0, 3840.0, 2160.0]] {
                    for scale in [60, 100, 160] {
                        for sf in [1.0, 1.25, 2.0] {
                            let s = Settings { corner: place.to_string(), scan_pos: place.to_string(), scale, scan_scale: scale, ..Settings::default() };
                            let (w, h) = logical_size(kind, &s);
                            let [x, y, w, h] = place_on(kind, &s, [mx, my, mw, mh], (w * sf, h * sf), sf);
                            assert!(x >= mx && y >= my && x + w <= mx + mw && y + h <= my + mh && w > 200.0 && h > 200.0, "{place} {mw}x{mh} {scale} % {sf}: {x} {y} {w} {h}");
                        }
                    }
                }
            }
        }
    }
}

impl Overlay {
    /// Where the window goes: (x, y, width, height) in screen pixels, plus the monitor's position, size and scale.
    fn frame(&self, s: &Settings) -> Option<([f64; 4], [f64; 4], f64)> {
        let m = game_monitor(&self.window).or_else(|| self.window.primary_monitor()).or_else(|| self.window.current_monitor())?;
        let sf = m.scale_factor() * desktop_scale();
        let (lw, lh) = logical_size(self.kind, s);
        let (mx, my) = (m.position().x as f64, m.position().y as f64);
        let (mw, mh) = (m.size().width as f64, m.size().height as f64);
        let at = place_on(self.kind, s, [mx, my, mw, mh], (lw * sf, lh * sf), sf);
        Some((at, [mx, my, mw, mh], sf))
    }

    /// Puts the window in the chosen corner of the main screen (the game's screen in most setups).
    fn place(&self, s: &Settings) {
        let Some(([x, y, w, h], _, _)) = self.frame(s) else { return };
        self.window.set_inner_size(PhysicalSize::new(w, h));
        self.window.set_outer_position(PhysicalPosition::new(x, y));
        OWN_RECTS.lock().unwrap()[slot(self.kind)] = Some((x as i32, y as i32, w as i32, h as i32));
    }

    /// Runs this in the page, as soon as the page is there: a window that was only just made gets its first message before its own script
    /// has run, and the message was lost then (the panel showed nothing, found 2026-12-29)
    fn tell(&self, js: &str) {
        let _ = self.webview.evaluate_script(&format!("(function go(n) {{ if (window.fd) {{ {js} }} else if (n) setTimeout(go, 15, n - 1); }})(400)"));
    }

    pub fn toast(&mut self, t: &Value, s: &Settings) {
        let o = json!({"corner": s.corner, "scale": s.scale, "seconds": s.seconds, "volume": s.volume,
                       "sound": s.sound, "up": s.sound_up, "down": s.sound_down});
        // Linux: the sound goes straight to the system. The web page needs extra GStreamer parts for it, and without
        // them it stops completely, so the pop-up never showed.
        let mut page = o.clone();
        if s.sound && !t["sound"].as_str().unwrap_or("").is_empty() {
            let down = t["sound"] == "down";
            let name = if down { &s.sound_down } else { &s.sound_up };
            if play_direct(if name == "custom" { if down { "custom_down" } else { "custom_up" } } else { name }, s.volume) {
                page["sound"] = json!(false);
            }
        }
        self.tell(&format!("fd.toast({t}, {page})"));
        crate::stream::mirror("toast", &json!({"t": t, "o": o, "screen": self.screen(s)}));
        self.show(s);
    }

    /// `hold`: the panel stays while the scoreboard key is held and fades out when it is let go (the reader says
    /// when); otherwise (the test button) it fades out after the pop-up time.
    pub fn panel(&mut self, p: &Value, s: &Settings, hold: bool) {
        let o = json!({"pos": s.scan_pos, "look": s.scan_look, "scale": s.scan_scale, "seconds": s.seconds.max(6), "hold": hold});
        self.tell(&format!("fd.panel({p}, {o})"));
        crate::stream::mirror("panel", &json!({"p": p, "o": o, "screen": self.screen(s)}));
        self.show(s);
    }

    /// Size of the screen the pop-ups show on and where this window sits on it, in the same pixels the page uses
    /// (logical), so the OBS copy (popups-bridge.js) draws the window at exactly the same place and size (1.0.21).
    fn screen(&self, s: &Settings) -> Value {
        match self.frame(s) {
            Some(([x, y, w, h], [mx, my, mw, mh], sf)) => {
                let sf = sf.max(0.5);
                let r = |v: f64| (v / sf * 10.0).round() / 10.0;
                json!({"w": r(mw), "h": r(mh), "win": {"x": r(x - mx), "y": r(y - my), "w": r(w), "h": r(h)}})
            }
            None => json!(null),
        }
    }

    /// The scoreboard key was let go: fade the panel out (the window hides itself when the fade is done).
    pub fn panel_hide(&mut self) {
        if self.visible {
            self.tell("fd.panelHide()");
        }
        crate::stream::mirror("panelhide", &json!({}));
    }

    /// Hands the player's own sound files (if any) to the overlay page.
    pub fn load_custom_sounds(&self) {
        for which in ["up", "down"] {
            let data = crate::settings::custom_sound(which).unwrap_or_default();
            self.tell(&format!("fd.setCustom({}, {})", json!(which), json!(data)));
        }
    }

    pub fn play(&self, sound: &str, volume: u32) {
        if play_direct(sound, volume) {
            return;
        }
        self.tell(&format!("fd.sound({}, {volume})", json!(sound)));
    }

    fn show(&mut self, s: &Settings) {
        if !self.visible {
            self.place(s);
        }
        self.visible = true;
        drawing(&self.webview, true);
        if self.kind == Kind::Panel {
            PANEL_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        show_no_focus(&self.window);
    }

    /// Out of sight while the game is not in front; what it shows goes on, and `back` brings it back (the copy on the stream stays)
    pub fn away(&mut self) {
        self.visible = false;
        OWN_RECTS.lock().unwrap()[slot(self.kind)] = None;
        hide_window(&self.window);
        drawing(&self.webview, false);
    }

    pub fn back(&mut self, s: &Settings) {
        self.show(s);
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn hide(&mut self) {
        // the OBS copy goes too (1.0.21): before, a window hidden at once (settings changed) stayed on stream
        if self.visible {
            crate::stream::mirror("hidewin", &json!({"kind": if self.kind == Kind::Panel { "panel" } else { "toast" }}));
        }
        self.visible = false;
        OWN_RECTS.lock().unwrap()[slot(self.kind)] = None;
        if self.kind == Kind::Panel {
            PANEL_SHOWN.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        hide_window(&self.window);
        drawing(&self.webview, false);
    }
}

/// Windows: a page nobody sees gives its graphics memory back, but only when it is told (WebView2 does not notice a hidden or minimized
/// window by itself). Scripts and sound go on. Linux: WebKit sees it on its own
pub fn drawing(w: &WebView, on: bool) {
    #[cfg(windows)]
    let _ = w.set_visible(on);
    #[cfg(not(windows))]
    let _ = (w, on);
}

/// Shows the window without taking focus away from the game and puts it above it.
#[cfg(windows)]
fn show_no_focus(w: &Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_EX_LAYERED,
    };
    let hwnd = HWND(w.hwnd() as _);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        // tao already made it see-through for the mouse (WS_EX_LAYERED | WS_EX_TRANSPARENT); keep those and add
        // "never activate" and "tool window" (no taskbar button, no Alt+Tab entry)
        let want = ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED).0;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want as isize);
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// tao never learned the window became visible (it was shown directly), so hide it directly too.
#[cfg(windows)]
fn hide_window(w: &Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    unsafe {
        let _ = ShowWindow(HWND(w.hwnd() as _), SW_HIDE);
    }
}

#[cfg(not(windows))]
fn hide_window(w: &Window) {
    w.set_visible(false);
}

#[cfg(not(windows))]
fn show_no_focus(w: &Window) {
    use gtk::prelude::WidgetExt as _;
    use tao::platform::unix::WindowExtUnix as _;
    w.set_visible(true);
    let g = w.gtk_window();
    // clicks go to whatever is below: no part of the window takes the mouse
    g.input_shape_combine_region(Some(&gtk::cairo::Region::create()));
    if let Some(win) = g.window() {
        win.raise();
    }
}
