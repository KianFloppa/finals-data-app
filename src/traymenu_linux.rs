//! 3.12.2 (Kian, 2026-12-23: the Linux tray menu was the desktop's, not ours): the tray menu of traymenu.rs for Wayland.
//! Same look as on Windows: true black, a thin line around, bold text, a highlight under the mouse.
//!
//! A Wayland window can't choose its place, so this uses layer surfaces (KDE Plasma has them): an invisible one over the
//! whole screen, which gets every mouse event (a click outside the menu closes it), and the menu as a part of it (a subsurface
//! that takes no clicks itself). Not two separate layers: then the desktop decides which one is in front, and with the
//! invisible one in front every click would close the menu without picking anything (probably Kian's report, 2026-12-25).
//! Its own connection and thread, gone as soon as the menu closes.
use crate::traymenu::Item;
use ab_glyph::{Font, FontRef, ScaleFont};
use rustix::event::{poll, PollFd, PollFlags};
use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1 as shape_dev, wp_cursor_shape_manager_v1 as shape_mgr};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1 as frac_mgr, wp_fractional_scale_v1 as frac};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer};

const ITEM_H: f32 = 34.0;
const LINE_H: f32 = 9.0;
const PAD_X: f32 = 22.0;
const PAD_Y: f32 = 5.0;
const FONT_PX: f32 = 20.0; // Nunito's line height; its letters are then as tall as the Windows menu's
const FONT: &[u8] = include_bytes!("../assets/Nunito-Bold.ttf");

/// Top and bottom of each item, and the full height.
fn rows(items: &[Item]) -> (Vec<(f32, f32)>, f32) {
    let mut y = PAD_Y;
    let mut out = Vec::new();
    for it in items {
        if it.line_above {
            y += LINE_H;
        }
        out.push((y, y + ITEM_H));
        y += ITEM_H;
    }
    (out, y + PAD_Y)
}

fn text_width(font: &FontRef, px: f32, text: &str) -> f32 {
    let f = font.as_scaled(px);
    text.chars().map(|c| f.h_advance(f.glyph_id(c))).sum()
}

/// Width and height of the menu in points.
pub fn size(items: &[Item]) -> (i32, i32) {
    let Ok(font) = FontRef::try_from_slice(FONT) else { return (240, rows(items).1 as i32) };
    let widest = items.iter().map(|i| text_width(&font, FONT_PX, &i.label)).fold(0.0, f32::max);
    ((widest + PAD_X * 2.0 + 24.0).max(220.0).ceil() as i32, rows(items).1.ceil() as i32)
}

/// Where the menu goes: over the mouse, kept inside the work area (left, top, right, bottom).
pub fn place(mouse: (i32, i32), size: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let ((x, y), (w, h), (l, t, r, b)) = (mouse, size, work);
    let top = if y - h < t { y } else { y - h };
    let left = if x + w > r { x - w } else { x };
    (left.clamp(l, (r - w).max(l)), top.clamp(t, (b - h).max(t)))
}

/// The menu as pixels (0xAARRGGBB), `w` x `h` real pixels at `scale`.
pub fn draw(items: &[Item], hover: Option<usize>, scale: f32, w: usize, h: usize) -> Vec<u32> {
    let mut px = vec![0xff00_0000u32; w * h];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, c: u32| {
        for y in y0..y1.min(h) {
            px[y * w + x0.min(w)..y * w + x1.min(w)].fill(c);
        }
    };
    let s = |v: f32| (v * scale).round() as usize;
    let one = s(1.0).max(1);
    let (rows, _) = rows(items);
    for (i, it) in items.iter().enumerate() {
        let (top, bottom) = rows[i];
        if it.line_above {
            let y = s(top - LINE_H / 2.0) - one;
            fill(s(8.0), y, w - s(8.0), y + one, 0xff2a_2a2a);
        }
        if hover == Some(i) {
            fill(s(4.0), s(top), w - s(4.0), s(bottom), 0xff26_2626);
        }
    }
    fill(0, 0, w, one, 0xff2a_2a2a);
    fill(0, h - one, w, h, 0xff2a_2a2a);
    fill(0, 0, one, h, 0xff2a_2a2a);
    fill(w - one, 0, w, h, 0xff2a_2a2a);
    let Ok(font) = FontRef::try_from_slice(FONT) else { return px };
    let f = font.as_scaled(FONT_PX * scale);
    for (i, it) in items.iter().enumerate() {
        let on = hover == Some(i);
        let light = if on { 255.0 } else { 230.0 };
        let back = if on { 38.0 } else { 0.0 };
        let (top, bottom) = rows[i];
        let base = ((top + bottom) * 0.5 * scale + (f.ascent() + f.descent()) * 0.5).round();
        let mut x = PAD_X * scale;
        for c in it.label.chars() {
            let id = f.glyph_id(c);
            let g = id.with_scale_and_position(FONT_PX * scale, ab_glyph::point(x, base));
            x += f.h_advance(id);
            let Some(o) = font.outline_glyph(g) else { continue };
            let b = o.px_bounds();
            o.draw(|gx, gy, cover| {
                let (xx, yy) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if xx >= 0 && yy >= 0 && (xx as usize) < w - one && (yy as usize) < h {
                    let v = (back + (light - back) * cover.clamp(0.0, 1.0)) as u32;
                    let p = &mut px[yy as usize * w + xx as usize];
                    *p = (*p).max(0xff00_0000 | v << 16 | v << 8 | v);
                }
            });
        }
    }
    px
}

/// Only one menu at a time: a second right-click message for the same click must not open another one over it.
static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opens the menu. `x`, `y`: where the desktop says the click was (only used when the mouse can't be asked).
pub fn show(x: i32, y: i32, items: Vec<Item>, on_pick: Arc<dyn Fn(usize) + Send + Sync>) {
    use std::sync::atomic::Ordering::SeqCst;
    if OPEN.swap(true, SeqCst) {
        return;
    }
    let r = std::thread::Builder::new().name("tray-menu".into()).spawn(move || {
        let words: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        let r = run(x, y, items);
        OPEN.store(false, SeqCst);
        match r {
            Ok((Some(i), _)) => {
                crate::log::log(format!("tray menu: {}", words[i]));
                on_pick(i);
            }
            Ok((None, why)) => crate::log::log(format!("tray menu closed: {why}")),
            Err(e) => crate::log::log(format!("tray menu failed: {e}")),
        }
    });
    if r.is_err() {
        OPEN.store(false, SeqCst);
    }
}

/// Can this desktop show the menu? (KDE Plasma on Wayland. Others keep their own menu: GNOME has no layer surfaces.)
pub fn supported() -> bool {
    let kde = std::env::var("XDG_CURRENT_DESKTOP").map(|d| d.to_uppercase().contains("KDE")).unwrap_or(false);
    if !kde || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    let Ok(conn) = Connection::connect_to_env() else { return false };
    let Ok((globals, _q)) = registry_queue_init::<State>(&conn) else { return false };
    let has = |n: &str| globals.contents().with_list(|l| l.iter().any(|g| g.interface == n));
    has("zwlr_layer_shell_v1") && has("wp_viewporter")
}

struct Menu {
    surface: wl_surface::WlSurface,
    part: wl_subsurface::WlSubsurface,
    view: wp_viewport::WpViewport,
    /// left, top on the screen
    at: (i32, i32),
    since: Instant,
}

struct State {
    items: Vec<Item>,
    size: (i32, i32),
    screen: Option<(i32, i32)>,
    work: Option<(i32, i32)>,
    mouse: Option<(i32, i32)>,
    hover: Option<usize>,
    scale: f32,
    redraw: bool,
    picked: Option<usize>,
    done: bool,
    why: &'static str,
    menu: Option<Menu>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    shapes: Option<shape_mgr::WpCursorShapeManagerV1>,
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Catcher,
    Probe,
}

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A shared memory picture for a surface.
fn buffer(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, w: i32, h: i32, px: &[u32]) -> Res<wl_buffer::WlBuffer> {
    let fd = rustix::fs::memfd_create("floppa-tray-menu", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = std::fs::File::from(fd);
    let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_ne_bytes()).collect();
    std::io::Write::write_all(&mut file, &bytes)?;
    let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
    let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    Ok(b)
}

/// What was picked, or why it closed without a pick.
fn run(x: i32, y: i32, items: Vec<Item>) -> Res<(Option<usize>, &'static str)> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let comp: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ())?;
    let subs: wl_subcompositor::WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let shell: shell::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ())?;
    let views: wp_viewporter::WpViewporter = globals.bind(&qh, 1..=1, ())?;
    let _seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ())?;
    let fracs: Option<frac_mgr::WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let mut st = State {
        size: size(&items),
        items,
        screen: None,
        work: None,
        mouse: None,
        hover: None,
        scale: 1.0,
        redraw: false,
        picked: None,
        done: false,
        why: "the desktop never answered",
        menu: None,
        pointer: None,
        keyboard: None,
        shapes: globals.bind(&qh, 1..=1, ()).ok(),
    };
    let all = layer::Anchor::Top | layer::Anchor::Bottom | layer::Anchor::Left | layer::Anchor::Right;
    let full = |zone: i32, which: Which| {
        let s = comp.create_surface(&qh, ());
        let l = shell.get_layer_surface(&s, None, shell::Layer::Overlay, "floppa-tray-menu".into(), &qh, which);
        l.set_anchor(all);
        l.set_size(0, 0);
        l.set_exclusive_zone(zone);
        if which == Which::Catcher {
            l.set_keyboard_interactivity(layer::KeyboardInteractivity::Exclusive);
        }
        s.commit();
        (s, l)
    };
    // over everything, the panels too; and one that is never shown, only asked for its size: the screen without panels
    let (catcher, _catcher_layer) = full(-1, Which::Catcher);
    let (probe, probe_layer) = full(0, Which::Probe);
    let _frac = fracs.as_ref().map(|f| f.get_fractional_scale(&catcher, &qh, ()));
    let catcher_view = views.get_viewport(&catcher, &qh, ());
    let clear = buffer(&shm, &qh, 1, 1, &[0])?;
    let start = Instant::now();
    let mut shown = false;
    let mut pic: Option<wl_buffer::WlBuffer> = None;
    while !st.done {
        if let (false, Some((w, h)), Some(_)) = (shown, st.screen, st.work) {
            shown = true;
            probe_layer.destroy();
            probe.destroy();
            catcher.attach(Some(&clear), 0, 0);
            catcher_view.set_destination(w.max(1), h.max(1));
            catcher.damage_buffer(0, 0, 1, 1);
            catcher.commit();
        }
        let late = start.elapsed() > Duration::from_millis(300);
        if let (true, None, Some((sw, sh)), Some((ww, wh))) = (shown && (st.mouse.is_some() || late), &st.menu, st.screen, st.work) {
            let (mx, my) = st.mouse.unwrap_or((x.clamp(0, sw), y.clamp(0, sh)));
            // the panel is taken to be on the side where the mouse is
            let (px, py) = (sw - ww, sh - wh);
            let work = (
                if px > 0 && mx < sw / 2 { px } else { 0 },
                if py > 0 && my < sh / 2 { py } else { 0 },
                if px > 0 && mx >= sw / 2 { ww } else { sw },
                if py > 0 && my >= sh / 2 { wh } else { sh },
            );
            let (left, top) = place((mx, my), st.size, work);
            let surface = comp.create_surface(&qh, ());
            let part = subs.get_subsurface(&surface, &catcher, &qh, ());
            part.set_position(left, top);
            part.set_desync();
            // no clicks of its own: they all go to the layer below, which knows where the menu is
            let none = comp.create_region(&qh, ());
            surface.set_input_region(Some(&none));
            none.destroy();
            let view = views.get_viewport(&surface, &qh, ());
            st.menu = Some(Menu { surface, part, view, at: (left, top), since: Instant::now() });
            st.hover = st.mouse.and_then(|m| st.item_at(m));
            st.redraw = true;
            catcher.commit(); // the menu's place counts from here on
        }
        if let (true, Some(m)) = (st.redraw, &st.menu) {
            {
                st.redraw = false;
                let (w, h) = ((st.size.0 as f32 * st.scale).round() as i32, (st.size.1 as f32 * st.scale).round() as i32);
                let b = buffer(&shm, &qh, w, h, &draw(&st.items, st.hover, st.scale, w as usize, h as usize))?;
                m.surface.attach(Some(&b), 0, 0);
                m.view.set_destination(st.size.0, st.size.1);
                m.surface.damage_buffer(0, 0, w, h);
                m.surface.commit();
                if let Some(old) = pic.replace(b) {
                    old.destroy();
                }
            }
        }
        conn.flush()?;
        if queue.dispatch_pending(&mut st)? > 0 {
            continue;
        }
        if let Some(guard) = conn.prepare_read() {
            let fd = guard.connection_fd();
            let mut fds = [PollFd::new(&fd, PollFlags::IN)];
            let wait = rustix::event::Timespec { tv_sec: 0, tv_nsec: 100_000_000 };
            let timeout = if st.menu.is_none() { Some(&wait) } else { None };
            if matches!(poll(&mut fds, timeout), Ok(n) if n > 0) {
                guard.read()?;
            }
        }
        queue.dispatch_pending(&mut st)?;
        if !shown && start.elapsed() > Duration::from_secs(3) {
            break; // the desktop never answered
        }
    }
    if let Some(m) = &st.menu {
        m.view.destroy();
        m.part.destroy();
        m.surface.destroy();
    }
    conn.flush()?;
    Ok((st.picked, st.why))
}

impl State {
    /// The mouse on the menu itself (its edges and lines too)?
    fn on_menu(&self, (x, y): (i32, i32)) -> bool {
        self.menu.as_ref().is_some_and(|m| x >= m.at.0 && y >= m.at.1 && x < m.at.0 + self.size.0 && y < m.at.1 + self.size.1)
    }
    fn item_at(&self, p: (i32, i32)) -> Option<usize> {
        let y = (p.1 - self.menu.as_ref()?.at.1) as f32;
        self.on_menu(p).then(|| rows(&self.items).0.iter().position(|(a, b)| y >= *a && y < *b)).flatten()
    }
    fn close(&mut self, why: &'static str) {
        self.done = true;
        self.why = why;
    }
    fn moved(&mut self, x: f64, y: f64) {
        let p = (x.floor() as i32, y.floor() as i32);
        self.mouse = Some(p);
        let h = self.item_at(p);
        self.set_hover(h);
    }
    fn set_hover(&mut self, h: Option<usize>) {
        if h != self.hover {
            self.hover = h;
            self.redraw = true;
        }
    }
}

impl Dispatch<layer::ZwlrLayerSurfaceV1, Which> for State {
    fn event(st: &mut Self, l: &layer::ZwlrLayerSurfaceV1, e: layer::Event, which: &Which, _: &Connection, _: &QueueHandle<Self>) {
        match e {
            layer::Event::Configure { serial, width, height } => {
                l.ack_configure(serial);
                let s = (width as i32, height as i32);
                match which {
                    Which::Catcher => st.screen = Some(s),
                    Which::Probe => st.work = Some(s),
                }
            }
            layer::Event::Closed if *which == Which::Catcher => st.close("by the desktop"),
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e else { return };
        if c.contains(wl_seat::Capability::Pointer) && st.pointer.is_none() {
            st.pointer = Some(seat.get_pointer(qh, ()));
        }
        if c.contains(wl_seat::Capability::Keyboard) && st.keyboard.is_none() {
            st.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(st: &mut Self, p: &wl_pointer::WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        const LEFT: u32 = 0x110;
        match e {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                if let Some(m) = &st.shapes {
                    let d = m.get_pointer(p, qh, ());
                    d.set_shape(serial, shape_dev::Shape::Default);
                    d.destroy();
                }
                st.moved(surface_x, surface_y);
            }
            wl_pointer::Event::Leave { .. } => st.set_hover(None),
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => st.moved(surface_x, surface_y),
            wl_pointer::Event::Button { button, state: WEnum::Value(s), .. } => {
                let Some(m) = st.mouse else { return };
                if st.on_menu(m) {
                    if s == wl_pointer::ButtonState::Released && button == LEFT && st.item_at(m).is_some() {
                        st.picked = st.item_at(m);
                        st.done = true;
                    }
                } else if s == wl_pointer::ButtonState::Pressed && st.menu.as_ref().is_some_and(|m| m.since.elapsed() > Duration::from_millis(250)) {
                    st.close("a click beside it"); // the rest of the click that opened it does not count
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        const ESC: u32 = 1;
        if let wl_keyboard::Event::Key { key: ESC, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } = e {
            st.close("Escape");
        }
    }
}

impl Dispatch<frac::WpFractionalScaleV1, ()> for State {
    fn event(st: &mut Self, _: &frac::WpFractionalScaleV1, e: frac::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let frac::Event::PreferredScale { scale } = e {
            st.scale = (scale as f32 / 120.0).clamp(0.5, 8.0);
            st.redraw = true;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore frac_mgr::WpFractionalScaleManagerV1);
delegate_noop!(State: ignore shape_mgr::WpCursorShapeManagerV1);
delegate_noop!(State: ignore shape_dev::WpCursorShapeDeviceV1);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_stays_on_the_screen() {
        let work = (0, 0, 1920, 1036); // a 44 px panel at the bottom
        assert_eq!(place((1500, 1060), (220, 121), work), (1500, 915)); // over the panel, not on it
        assert_eq!(place((1900, 1060), (220, 121), work), (1680, 915)); // at the right edge: to the left of the mouse
        assert_eq!(place((100, 20), (220, 121), (0, 44, 1920, 1080)), (100, 44)); // a panel at the top
    }
    /// By hand on a real KDE desktop (or KWin alone): opens the menu, prints what was picked.
    #[test]
    #[ignore]
    fn open_it() {
        let it = |l: &str| Item { label: l.into(), line_above: false };
        println!("picked {:?}", run(600, 500, vec![it("Open"), it("Check for updates"), it("Exit")]).unwrap());
    }
}
