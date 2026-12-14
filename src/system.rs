//! The small per-system pieces: is THE FINALS running, is it in front, is Tab held,
//! start with the computer, open a link in the normal browser.
//! Nothing here touches the game: it only looks at the process list and the keyboard state,
//! like a voice chat's push-to-talk key does.

/// THE FINALS' process (the game's project name was "Discovery"). Same name under Proton on Linux.
pub const GAME_EXE: &str = "discovery.exe";

#[cfg(windows)]
mod imp {
    use super::GAME_EXE;
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_TAB};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::{HSTRING, PCWSTR, w};

    pub fn game_pid() -> Option<u32> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut found = None;
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                    if name.eq_ignore_ascii_case(GAME_EXE) {
                        found = Some(e.th32ProcessID);
                        break;
                    }
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            found
        }
    }

    pub fn game_in_front(pid: u32) -> bool {
        unsafe {
            let h: HWND = GetForegroundWindow();
            if h.0.is_null() {
                return false;
            }
            let mut p = 0u32;
            GetWindowThreadProcessId(h, Some(&mut p));
            p == pid
        }
    }

    pub fn tab_down() -> bool {
        unsafe { (GetAsyncKeyState(VK_TAB.0 as i32) as u16 & 0x8000) != 0 }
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
    use super::GAME_EXE;
    use std::sync::OnceLock;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    pub fn game_pid() -> Option<u32> {
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
            if comm.trim().eq_ignore_ascii_case(GAME_EXE) {
                return Some(pid);
            }
            // Proton sometimes shows the loader in "comm"; the command line still names the exe
            if comm.contains("wine") || comm.contains("preloader") {
                let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
                let cmd = String::from_utf8_lossy(&cmd).to_lowercase();
                if cmd.split('\0').next().is_some_and(|a| a.ends_with(GAME_EXE)) {
                    return Some(pid);
                }
            }
        }
        None
    }

    fn x11() -> Option<&'static (RustConnection, usize)> {
        static C: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
        C.get_or_init(|| std::env::var_os("DISPLAY").and_then(|_| RustConnection::connect(None).ok())).as_ref()
    }

    /// On Linux the scoreboard reader needs X11 (Proton games run under XWayland, which is X11).
    pub fn game_in_front(_pid: u32) -> bool {
        x11().is_some()
    }

    pub fn tab_down() -> bool {
        let Some((c, _)) = x11() else { return false };
        // Tab is key code 23 on every X11 keyboard map
        c.query_keymap().ok().and_then(|r| r.reply().ok()).is_some_and(|k| k.keys[23 / 8] & (1 << (23 % 8)) != 0)
    }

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
                "[Desktop Entry]\nType=Application\nName=FINALS DATA\nComment=THE FINALS rank overlay\nExec=\"{}\" --tray\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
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

    /// Puts FINALS DATA in the Linux app menu (desktop entry + icon), so it can be started like any app.
    /// Only written when missing or when the file was moved; nothing outside the user's own folders.
    pub fn menu_entry() {
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
        let data = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
        let Ok(exe) = std::env::current_exe() else { return };
        let icon = data.join("icons/hicolor/256x256/apps/finals-data.png");
        let entry = data.join("applications/finals-data.desktop");
        let body = format!(
            "[Desktop Entry]\nType=Application\nName=FINALS DATA\nGenericName=THE FINALS rank overlay\nComment=Live rank pop-ups for THE FINALS and the FINALS DATA site\nExec=\"{}\"\nIcon=finals-data\nTerminal=false\nCategories=Game;Utility;\nStartupWMClass=FinalsData\n",
            exe.display()
        );
        if std::fs::read_to_string(&entry).ok().as_deref() != Some(body.as_str()) {
            if let Some(d) = entry.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&entry, body);
        }
        if !icon.exists() {
            if let Some(d) = icon.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&icon, include_bytes!("../assets/icon/icon256.png"));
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
