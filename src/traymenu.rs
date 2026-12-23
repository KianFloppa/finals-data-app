//! The tray icon's right-click menu on Windows, drawn by the app in the same look as Floppa StreamChat's and Floppa
//! Studio's tray menus (true black, a thin line around, larger bold text, a highlight under the mouse) instead of the
//! plain Windows menu, which can't be styled. Copied from Floppa StreamChat (src/traymenu.rs, MIT). Linux: linuxtray.rs
//! (KDE Plasma: the same look, traymenu_linux.rs; other desktops draw tray menus themselves).
//! It is a small native popup on its own thread: it opens at the mouse, closes when it loses the focus, on Escape,
//! or after a pick, and then calls `on_pick` with the item's number (separators not counted).

#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Item {
    pub label: String,
    /// a thin line above this item
    pub line_above: bool,
}

#[cfg(windows)]
pub use imp::show;

#[cfg(windows)]
#[allow(unsafe_op_in_unsafe_fn)] // a small Win32 window: every call in these functions is a plain Win32 call
mod imp {
    use super::Item;
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const ITEM_H: i32 = 34;
    const LINE_H: i32 = 9;
    const PAD_X: i32 = 22;
    const FONT_PX: i32 = 15;

    struct Menu {
        items: Vec<Item>,
        hover: Option<usize>,
        dpi: u32,
        font: HFONT,
        on_pick: Arc<dyn Fn(usize) + Send + Sync>,
        picked: Option<usize>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rgb(r: u8, g: u8, b: u8) -> u32 {
        r as u32 | (g as u32) << 8 | (b as u32) << 16
    }

    /// Opens the menu at a screen position (physical pixels, the mouse position of the click).
    pub fn show(x: i32, y: i32, items: Vec<Item>, on_pick: Arc<dyn Fn(usize) + Send + Sync>) {
        let _ = std::thread::Builder::new().name("tray-menu".into()).spawn(move || unsafe { run(x, y, items, on_pick) });
    }

    fn s(m: &Menu, v: i32) -> i32 {
        v * m.dpi as i32 / 96
    }

    /// Top of each item (y) in client pixels, and the full height.
    fn layout(m: &Menu) -> (Vec<(i32, i32)>, i32) {
        let mut y = s(m, 5);
        let mut out = Vec::new();
        for it in &m.items {
            if it.line_above {
                y += s(m, LINE_H);
            }
            out.push((y, y + s(m, ITEM_H)));
            y += s(m, ITEM_H);
        }
        (out, y + s(m, 5))
    }

    unsafe fn run(x: i32, y: i32, items: Vec<Item>, on_pick: Arc<dyn Fn(usize) + Send + Sync>) {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("FinalsDataTrayMenu");
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(proc_),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let menu = Box::into_raw(Box::new(Menu { items, hover: None, dpi: 96, font: std::ptr::null_mut(), on_pick, picked: None }));
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            x,
            y,
            10,
            10,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            menu as _,
        );
        if hwnd.is_null() {
            drop(Box::from_raw(menu));
            return;
        }
        // size in the scale of the screen it opens on
        let m = &mut *menu;
        m.dpi = GetDpiForWindow(hwnd).max(96);
        let face = wide("Segoe UI");
        m.font = CreateFontW(-s(m, FONT_PX), 0, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let dc = GetDC(hwnd);
        let old = SelectObject(dc, m.font as _);
        let mut widest = 0;
        for it in &m.items {
            let w = wide(&it.label);
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, w.as_ptr(), (w.len() - 1) as i32, &mut sz);
            widest = widest.max(sz.cx);
        }
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
        let width = (widest + s(m, PAD_X) * 2 + s(m, 24)).max(s(m, 220));
        let (_, height) = layout(m);
        // above the mouse (the taskbar is usually at the bottom), kept inside the screen's work area
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let a = mi.rcWork;
        let mut left = x;
        let mut top = y - height;
        if top < a.top {
            top = y;
        }
        if left + width > a.right {
            left = x - width;
        }
        left = left.clamp(a.left, (a.right - width).max(a.left));
        top = top.clamp(a.top, (a.bottom - height).max(a.top));
        SetWindowPos(hwnd, HWND_TOPMOST, left, top, width, height, SWP_SHOWWINDOW);
        // a menu takes the focus, so a click anywhere else closes it
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe fn menu(hwnd: HWND) -> *mut Menu {
        GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Menu
    }

    unsafe fn item_at(m: &Menu, y: i32) -> Option<usize> {
        layout(m).0.iter().position(|(a, b)| y >= *a && y < *b)
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_NCCREATE => {
                let cs = lp as *const CREATESTRUCTW;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_ACTIVATE => {
                if (wp & 0xFFFF) as u32 == WA_INACTIVE {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_KEYDOWN => {
                if wp as u16 == VK_ESCAPE_CODE {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_MOUSEMOVE => {
                let m = menu(hwnd);
                if !m.is_null() {
                    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
                    let h = item_at(&*m, y);
                    if h != (*m).hover {
                        (*m).hover = h;
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    TrackMouseEvent(&mut t);
                }
                0
            }
            WM_MOUSELEAVE_CODE => {
                let m = menu(hwnd);
                if !m.is_null() && (*m).hover.is_some() {
                    (*m).hover = None;
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                let m = menu(hwnd);
                if !m.is_null() {
                    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
                    if let Some(i) = item_at(&*m, y) {
                        (*m).picked = Some(i);
                        DestroyWindow(hwnd);
                    }
                }
                0
            }
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_DESTROY => {
                let m = menu(hwnd);
                if !m.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let m = Box::from_raw(m);
                    if !m.font.is_null() {
                        DeleteObject(m.font as _);
                    }
                    if let Some(i) = m.picked {
                        (m.on_pick)(i);
                    }
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    // not in every windows-sys feature set under these names
    const VK_ESCAPE_CODE: u16 = 0x1B;
    const WM_MOUSELEAVE_CODE: u32 = 0x02A3;

    unsafe fn paint(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let m = menu(hwnd);
        if !m.is_null() {
            let m = &*m;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let black = CreateSolidBrush(0);
            FillRect(dc, &rc, black);
            DeleteObject(black as _);
            let line = CreateSolidBrush(rgb(0x2a, 0x2a, 0x2a));
            FrameRect(dc, &rc, line);
            let hover = CreateSolidBrush(rgb(0x26, 0x26, 0x26));
            let (rows, _) = layout(m);
            SetBkMode(dc, TRANSPARENT as _);
            let old = SelectObject(dc, m.font as _);
            for (i, it) in m.items.iter().enumerate() {
                let (top, bottom) = rows[i];
                if it.line_above {
                    let lr = RECT { left: s(m, 8), top: top - s(m, LINE_H) / 2 - 1, right: rc.right - s(m, 8), bottom: top - s(m, LINE_H) / 2 };
                    FillRect(dc, &lr, line);
                }
                if m.hover == Some(i) {
                    let hr = RECT { left: s(m, 4), top, right: rc.right - s(m, 4), bottom };
                    FillRect(dc, &hr, hover);
                }
                SetTextColor(dc, if m.hover == Some(i) { rgb(0xff, 0xff, 0xff) } else { rgb(0xe6, 0xe6, 0xe6) });
                let mut tr = RECT { left: s(m, PAD_X), top, right: rc.right - s(m, PAD_X), bottom };
                let w = wide(&it.label);
                DrawTextW(dc, w.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            }
            SelectObject(dc, old);
            DeleteObject(line as _);
            DeleteObject(hover as _);
        }
        EndPaint(hwnd, &ps);
    }
}
