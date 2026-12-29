//! The small per-system pieces: is THE FINALS running, is it in front, is Tab held,
//! start with the computer, open a link in the normal browser.
//! Nothing here touches the game: it only looks at the process list and the keyboard state,
//! like a voice chat's push-to-talk key does.

/// THE FINALS' program (the game's project name was "Discovery"). Since late 2026 the game itself runs as
/// `Discovery\Binaries\Win64\Discovery-e.exe` or `Discovery-d.exe`; `Discovery.exe` in the main folder is the
/// launcher. Any of them counts. Same names under Proton on Linux.
pub fn is_game_exe(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    let n = n.rsplit(['/', '\\']).next().unwrap_or(&n);
    n == "discovery.exe" || (n.starts_with("discovery-") && n.ends_with(".exe") && n.len() <= 28)
}

/// This thread only gets the processor time that everybody else leaves: for work nobody must notice in the game. It can't be undone,
/// so it is only for threads that end after their work.
pub fn step_back() {
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn sched_setscheduler(pid: i32, policy: i32, param: *const i32) -> i32;
        }
        // SCHED_IDLE; it has no priorities, so the parameter is one 0
        unsafe { sched_setscheduler(0, 5, &0) };
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

/// OBS or Floppa Studio by the name of its program (Linux cuts names at 15 letters)
fn is_streaming_app(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    ["obs", "obs64.exe", "obs32.exe", "floppastudio.exe", "floppa-studio", "streamlabs obs.exe"].contains(&n.as_str())
}

/// Somebody plays or streams: nothing starts by itself then, no look for updates and no download. Asked for by hand it still works.
pub fn playing_or_streaming() -> bool {
    if game_pid().is_some() {
        return true;
    }
    #[cfg(windows)]
    return imp::processes().iter().any(|(_, n)| is_streaming_app(n));
    #[cfg(not(windows))]
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().as_encoded_bytes()[0].is_ascii_digit() && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| is_streaming_app(&c))
    })
}

/// The launcher stays small; when both run, the game itself is the one to watch (its window is the game).
fn is_launcher(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("discovery.exe")
}

#[cfg(windows)]
mod imp {
    use super::{is_game_exe, is_launcher};
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_TAB};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::{HSTRING, PCWSTR, w};

    /// Every running program: (process id, file name). About a millisecond.
    pub fn processes() -> Vec<(u32, String)> {
        let mut out = vec![];
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    pub fn game_pids() -> Vec<u32> {
        let mut found: Vec<(u32, String)> = processes().into_iter().filter(|(_, n)| is_game_exe(n)).collect();
        found.sort_by_key(|(_, n)| is_launcher(n)); // the game itself first, the launcher last
        found.into_iter().map(|(p, _)| p).collect()
    }

    pub fn game_pid() -> Option<u32> {
        game_pids().into_iter().next()
    }

    pub fn game_in_front(pid: u32) -> bool {
        unsafe {
            let h: HWND = GetForegroundWindow();
            if h.0.is_null() {
                return false;
            }
            let mut p = 0u32;
            GetWindowThreadProcessId(h, Some(&mut p));
            p == pid || (p != 0 && processes().iter().any(|(id, n)| *id == p && is_game_exe(n)))
        }
    }

    /// The place of the window in front, when it is the game's (x, y, width, height in screen pixels). Asked before our own opens.
    pub fn game_window() -> Option<(i32, i32, i32, i32)> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        if !game_has_focus() {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(GetForegroundWindow(), &mut r).ok()? };
        Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    }

    pub fn game_has_focus() -> bool {
        game_pid().is_some_and(game_in_front)
    }

    pub fn window_in_front() -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    /// Shows the app's own window, in front. Allowed right after its hotkey; tao's own way would send a fake Alt key to get it.
    pub fn to_front(w: &tao::window::Window) {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
        w.set_visible(true);
        unsafe {
            let _ = SetForegroundWindow(HWND(w.hwnd() as *mut _));
        }
    }

    /// The window from before is in front again, like after Alt+Tab
    pub fn give_back(before: isize) {
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
        let h = HWND(before as *mut _);
        unsafe {
            if before != 0 && IsWindow(Some(h)).as_bool() {
                let _ = SetForegroundWindow(h);
            }
        }
    }

    /// Is this key (a Windows virtual key code, mouse buttons included) held right now.
    pub fn key_down(vk: u16) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    #[allow(dead_code)]
    pub fn tab_down() -> bool {
        key_down(VK_TAB.0)
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
        let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let name = w!("FINALS DATA");
        unsafe {
            if on {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let cmd = format!("\"{}\" --tray", exe.display());
                let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(wide.as_ptr() as _), (wide.len() * 2) as u32)
                    .ok()
                    .map_err(|e| e.to_string())
            } else {
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name);
                Ok(())
            }
        }
    }

    pub fn open_url(url: &str) {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let u = HSTRING::from(url);
        unsafe {
            ShellExecuteW(None, w!("open"), PCWSTR(u.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{is_game_exe, is_launcher};
    use std::sync::OnceLock;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    pub fn game_pids() -> Vec<u32> {
        let mut found: Vec<(u32, bool)> = vec![];
        let Ok(dir) = std::fs::read_dir("/proc") else { return vec![] };
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
            if is_game_exe(&comm) {
                found.push((pid, is_launcher(&comm)));
                continue;
            }
            // Under Proton "comm" is the main thread's name, which Unreal games change ("GameThread"), or the loader's;
            // the command line still starts with the exe
            let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            let first = cmd.split(|b| *b == 0).next().unwrap_or_default();
            let a = String::from_utf8_lossy(first);
            if is_game_exe(&a) {
                found.push((pid, is_launcher(a.rsplit(['/', '\\']).next().unwrap_or(&a))));
            }
        }
        found.sort_by_key(|&(_, l)| l);
        found.into_iter().map(|(p, _)| p).collect()
    }

    pub fn game_pid() -> Option<u32> {
        game_pids().into_iter().next()
    }

    fn x11() -> Option<&'static (RustConnection, usize)> {
        static C: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
        C.get_or_init(|| std::env::var_os("DISPLAY").and_then(|_| RustConnection::connect(None).ok())).as_ref()
    }

    /// Is the game the window somebody plays in right now? Up to 1.15.2 this said yes always, so pop-ups and lobby ranks showed over
    /// every other program too. A game with a Wayland window of its own is not in X11's list: then it is in front when no X11 window is
    pub fn game_in_front(_pid: u32) -> bool {
        x11().is_some() && if game_xid().is_some() { game_has_focus() } else { active_window().is_none_or(|w| w == 0) }
    }

    /// Linux: only Tab is supported (X11 key code 23); other keys need a keyboard-map lookup.
    pub fn key_down(_vk: u16) -> bool {
        tab_down()
    }

    pub fn tab_down() -> bool {
        let Some((c, _)) = x11() else { return false };
        // Tab is key code 23 on every X11 keyboard map
        c.query_keymap().ok().and_then(|r| r.reply().ok()).is_some_and(|k| k.keys[23 / 8] & (1 << (23 % 8)) != 0)
    }

    /// The game's window under Proton (x, y, width, height in screen pixels), found by the class Steam gives it.
    pub fn game_window() -> Option<(i32, i32, i32, i32)> {
        game_find().map(|g| g.1)
    }

    fn game_xid() -> Option<u32> {
        game_find().map(|g| g.0)
    }

    fn game_find() -> Option<(u32, (i32, i32, i32, i32))> {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::AtomEnum;
        let (c, screen) = x11()?;
        let root = c.setup().roots[*screen].root;
        let list = c.intern_atom(false, b"_NET_CLIENT_LIST").ok()?.reply().ok()?.atom;
        let all = c.get_property(false, root, list, AtomEnum::WINDOW, 0, 4096).ok()?.reply().ok()?;
        let mut best: Option<(u32, (i32, i32, i32, i32))> = None;
        for w in all.value32()? {
            let Some(class) = c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).ok().and_then(|r| r.reply().ok()) else { continue };
            if !String::from_utf8_lossy(&class.value).contains("steam_app_2073850") {
                continue;
            }
            let Some(g) = c.get_geometry(w).ok().and_then(|r| r.reply().ok()) else { continue };
            let Some(at) = c.translate_coordinates(w, root, 0, 0).ok().and_then(|r| r.reply().ok()) else { continue };
            let r = (at.dst_x as i32, at.dst_y as i32, g.width as i32, g.height as i32);
            if best.is_none_or(|(_, b)| r.2 * r.3 > b.2 * b.3) {
                best = Some((w, r));
            }
        }
        best
    }

    fn active_window() -> Option<u32> {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::AtomEnum;
        let (c, screen) = x11()?;
        let root = c.setup().roots[*screen].root;
        let active = c.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
        c.get_property(false, root, active, AtomEnum::WINDOW, 0, 1).ok()?.reply().ok()?.value32()?.next()
    }

    /// Whose window has the focus: the game's? (the desktop says which one is active)
    pub fn game_has_focus() -> bool {
        use x11rb::protocol::xproto::AtomEnum;
        let look = || -> Option<bool> {
            let class = x11()?.0.get_property(false, active_window()?, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).ok()?.reply().ok()?;
            Some(String::from_utf8_lossy(&class.value).contains("steam_app_2073850"))
        };
        look().unwrap_or(false)
    }

    pub fn window_in_front() -> isize {
        0
    }

    /// Shows the app's own window, in front. Desktops keep a window that opens "by itself" in the background, but this one was asked
    /// for with a key: so the app asks for it the way a taskbar does (_NET_ACTIVE_WINDOW, source 2), until it has the focus.
    pub fn to_front(w: &tao::window::Window) {
        use gtk::prelude::{Cast as _, WidgetExt as _};
        use tao::platform::unix::WindowExtUnix as _;
        let g = w.gtk_window();
        g.realize(); // before its first show it has no number yet
        let id = g.window().and_then(|x| x.downcast::<gdkx11::X11Window>().ok()).map(|x| x.xid() as u32);
        if let Some(id) = id {
            belongs_to_game(id);
        }
        w.set_visible(true);
        w.set_focus();
        let Some(id) = id else { return };
        std::thread::spawn(move || {
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if active_window() == Some(id) || ask_front(id).is_none() {
                    return;
                }
            }
        });
    }

    /// Tells the desktop that this window is a part of the game's (like a dialog). Without it the desktop took it for another program,
    /// and put the full screen game behind the taskbar the moment it opened
    fn belongs_to_game(id: u32) {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{AtomEnum, PropMode};
        use x11rb::wrapper::ConnectionExt as _;
        let (Some((c, _)), Some(game)) = (x11(), game_xid()) else { return };
        let _ = c.change_property32(PropMode::REPLACE, id, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[game]);
        let _ = c.flush();
    }

    fn ask_front(id: u32) -> Option<()> {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{ClientMessageEvent, EventMask};
        let (c, screen) = x11()?;
        let root = c.setup().roots[*screen].root;
        let active = c.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
        let m = ClientMessageEvent::new(32, id, active, [2, 0, 0, 0, 0]);
        c.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, m).ok()?;
        c.flush().ok()
    }

    /// The desktop itself gives the focus back to the window from before
    pub fn give_back(_before: isize) {}

    pub fn x11_conn() -> Option<&'static (RustConnection, usize)> {
        x11()
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        let dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
            .ok_or("no home folder")?
            .join("autostart");
        let file = dir.join("finals-data.desktop");
        if on {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let body = format!(
                "[Desktop Entry]\nType=Application\nName=FINALS-DATA\nComment=THE FINALS rank overlay\nExec=\"{}\" --tray\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                exe.display()
            );
            std::fs::write(&file, body).map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(&file);
            Ok(())
        }
    }

    pub fn open_url(url: &str) {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }

    /// The icon's name in the app menu. A new logo gets a new name: desktops keep the picture they once loaded for a name,
    /// so the taskbar would show the old one until the next login
    const ICON: &str = "finals-data-2";

    /// Puts FINALS-DATA in the Linux app menu (desktop entry + icon), so it can be started like any app.
    /// Only written when missing or when the file was moved; nothing outside the user's own folders.
    pub fn menu_entry() {
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
        let data = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".local/share"));
        let Ok(exe) = std::env::current_exe() else { return };
        let icon = data.join("icons/hicolor/256x256/apps").join(format!("{ICON}.png"));
        let entry = data.join("applications/finals-data.desktop");
        // KDE only lets programs whose entry asks for it read the screen (lobby ranks). FloppaOS brings its own menu
        // entry, so ours stays out of the menu there and only carries that line.
        let body = format!(
            "[Desktop Entry]\nType=Application\nName=FINALS-DATA\nGenericName=THE FINALS rank overlay\nComment=Live rank pop-ups for THE FINALS and the FINALS-DATA site\nExec=\"{}\"\nIcon={ICON}\nTerminal=false\nCategories=Game;Utility;\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n{}",
            exe.display(),
            if exe.to_string_lossy().contains("/floppaos/apps/") { "NoDisplay=true\n" } else { "StartupWMClass=FinalsData\n" }
        );
        let changed = std::fs::read_to_string(&entry).ok().as_deref() != Some(body.as_str());
        if changed {
            if let Some(d) = entry.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&entry, body);
        }
        let png = include_bytes!("../assets/icon/icon256.png");
        if std::fs::read(&icon).ok().as_deref() != Some(png.as_slice()) {
            if let Some(d) = icon.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&icon, png);
        }
        let _ = std::fs::remove_file(icon.with_file_name("finals-data.png")); // the logo until 1.12.0
        if changed {
            crate::linuxtray::entries_changed();
        }
    }
}

pub use imp::*;

/// Opens a folder in the file manager (Explorer, or the Linux file manager).
pub fn open_path(p: &std::path::Path) {
    if !p.is_dir() {
        return;
    }
    #[cfg(windows)]
    open_url(&p.display().to_string());
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(p).spawn();
    }
}

/// Opens only real web links (http/https) in the normal browser.
pub fn open_link(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        open_url(url);
    }
}

#[cfg(test)]
mod tests {
    use super::{is_game_exe, is_launcher};

    #[test]
    fn every_game_program_name_counts() {
        for n in ["Discovery.exe", "discovery.exe", "Discovery-e.exe", "Discovery-d.exe", "DISCOVERY-E.EXE",
                  "Discovery-Win64-Shipping.exe", "C:\\Games\\The Finals\\Discovery\\Binaries\\Win64\\Discovery-e.exe",
                  "Z:/home/u/.steam/steamapps/common/The Finals/Discovery.exe", "Discovery-e.exe\n"] {
            assert!(is_game_exe(n), "{n}");
        }
        for n in ["WD Discovery.exe", "discovery", "Discovery-e.dll", "notdiscovery.exe", "Discovery-e.exe.bak", ""] {
            assert!(!is_game_exe(n), "{n}");
        }
        assert!(is_launcher("Discovery.exe") && !is_launcher("Discovery-e.exe"));
    }
}
