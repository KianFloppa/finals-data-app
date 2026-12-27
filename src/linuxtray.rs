//! The tray icon on Linux. The desktop draws the menu itself (KDE, GNOME and the others), from our words: ksni. Until 1.7.0
//! KDE got a black menu of our own, which on KDE 6.8 closed itself again right after it opened.
use crate::traymenu::Item;
use std::sync::Arc;
use zbus::blocking::Connection;

pub enum Click {
    Left,
    /// a pick in the menu: its place in the list
    Item(usize),
}

type Menu = Arc<dyn Fn() -> Vec<Item> + Send + Sync>;
type On = Arc<dyn Fn(Click) + Send + Sync>;
/// width, height, ARGB bytes
type Pix = (i32, i32, Vec<u8>);

struct Look {
    title: String,
    pix: Pix,
}

#[derive(Clone)]
pub struct Tray(ksni::blocking::Handle<Plain>);

fn argb(mut rgba: Vec<u8>, w: u32, h: u32) -> Pix {
    for px in rgba.chunks_exact_mut(4) {
        px.rotate_right(1);
    }
    (w as i32, h as i32, rgba)
}

/// Shows the icon. `menu` is asked for the items each time the menu opens. None: there is no way to show one.
pub fn start(id: &str, title: &str, rgba: Vec<u8>, w: u32, h: u32, menu: Menu, on: On) -> Option<Tray> {
    let look = Look { title: title.into(), pix: argb(rgba, w, h) };
    use ksni::blocking::TrayMethods;
    let h = Plain { id: id.into(), look, menu, on }.assume_sni_available(true).spawn().ok()?;
    Some(Tray(h))
}

/// A Wayland window can't hide itself, come back or come to the front; through Xwayland (every desktop with Wayland
/// brings it along) it can. True: there is an X server, so an app with a tray should make its window there.
#[allow(dead_code)] // for the apps that hide their window
pub fn x_server() -> bool {
    let d = std::env::var("DISPLAY").unwrap_or_default();
    let n = d.strip_prefix(':').unwrap_or("").split('.').next().unwrap_or("");
    !n.is_empty() && std::os::unix::net::UnixStream::connect(format!("/tmp/.X11-unix/X{n}")).is_ok()
}

/// Is there a tray on this desktop at all? Without one an app must never hide its window.
#[allow(dead_code)] // for the apps that hide their window
pub fn has_place() -> bool {
    let Ok(c) = Connection::session() else { return false };
    c.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some("org.freedesktop.DBus.Properties"), "Get", &(WATCHER, "IsStatusNotifierHostRegistered"))
        .ok()
        .and_then(|m| m.body().deserialize::<zbus::zvariant::OwnedValue>().ok())
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

#[allow(dead_code)] // not every app changes its icon or text
impl Tray {
    /// The text when the mouse is over the icon.
    pub fn set_tooltip(&self, text: &str) {
        self.0.update(|p| p.look.title = text.into());
    }
    pub fn set_icon(&self, rgba: Vec<u8>, w: u32, h: u32) {
        let pix = argb(rgba, w, h);
        self.0.update(|p| p.look.pix = pix);
    }
    /// The menu's words changed: the desktop keeps a copy.
    pub fn refresh(&self) {
        self.0.update(|_| ());
    }
}

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

struct Plain {
    id: String,
    look: Look,
    menu: Menu,
    on: On,
}

impl ksni::Tray for Plain {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn title(&self) -> String {
        self.look.title.clone()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let (width, height, data) = self.look.pix.clone();
        vec![ksni::Icon { width, height, data }]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.look.title.clone(), ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on)(Click::Left)
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};
        let mut out = Vec::new();
        for (i, it) in (self.menu)().into_iter().enumerate() {
            if it.line_above {
                out.push(MenuItem::Separator);
            }
            out.push(StandardItem { label: it.label, activate: Box::new(move |t: &mut Self| (t.on)(Click::Item(i))), ..Default::default() }.into());
        }
        out
    }
}

/// On Wayland the taskbar takes a window's icon from the app's desktop entry and from nowhere else. An app that is not in
/// the app menu gets an entry that no menu lists (NoDisplay), only for the name and the icon. `app_id`: the window's.
#[allow(dead_code)] // for the apps without an entry of their own
pub fn window_icon(app_id: &str, name: &str, png: &[u8]) {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let data = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".local/share"));
    let entry = data.join("applications").join(format!("{app_id}.desktop"));
    let old = std::fs::read_to_string(&entry).unwrap_or_default();
    let Ok(exe) = std::env::current_exe() else { return };
    if !old.is_empty() && !hidden_entry(&old) {
        return; // a real one
    }
    let icon = data.join("icons").join(format!("{app_id}-window.png"));
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec=\"{}\"\nIcon={}\nTerminal=false\nStartupWMClass={app_id}\nNoDisplay=true\n",
        exe.display(),
        icon.display()
    );
    if old == text && icon.is_file() {
        return;
    }
    let _ = std::fs::create_dir_all(data.join("applications"));
    let _ = std::fs::create_dir_all(data.join("icons"));
    let _ = std::fs::write(&icon, png);
    let _ = std::fs::write(&entry, text);
    entries_changed();
}

/// KDE keeps its own copy of all entries: it reads them again
pub fn entries_changed() {
    std::thread::spawn(|| {
        for tool in ["kbuildsycoca6", "kbuildsycoca5"] {
            let quiet = std::process::Stdio::null;
            if std::process::Command::new(tool).stdout(quiet()).stderr(quiet()).status().is_ok() {
                break;
            }
        }
    });
}

/// Is this desktop entry one of `window_icon`'s?
#[allow(dead_code)]
pub fn hidden_entry(text: &str) -> bool {
    text.lines().any(|l| l == "NoDisplay=true")
}
