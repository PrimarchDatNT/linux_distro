#![cfg(target_os = "linux")]
//! Thanh tiêu đề và viền do compositor vẽ cho cửa sổ tự do ở Desktop 3.
//!
//! - Chỉ vẽ cho app đã đồng ý để compositor lo viền (xdg-decoration "server-side": foot,
//!   alacritty, kitty, app Qt, Chromium…). App tự vẽ thanh tiêu đề (GTK, Firefox) giữ thanh của nó.
//! - Khung của một cửa sổ = thanh tiêu đề cao [`TITLE_H`] + phần nội dung của app. Mô hình
//!   `layout::Floating` tính theo khung; app chỉ được báo cỡ phần nội dung.
//! - Kéo thanh tiêu đề để di chuyển, bấm đúp để phóng to / thu về; ba nút thu nhỏ, phóng to, đóng;
//!   kéo vùng [`RESIZE_OUT`] px ngoài mép khung (hoặc mép trên thanh tiêu đề) để đổi cỡ.
//! - Viền 1 px quanh khung: xanh khi cửa sổ đang chọn, xám khi không; cửa sổ phóng to không có viền.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use layout::WinId;
use smithay::backend::allocator::Fourcc;
use smithay::backend::input::ButtonState;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::solid::SolidColorBuffer;
use smithay::desktop::{Window, WindowSurfaceType};
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::utils::{Logical, Point, Rectangle, Serial, Transform};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

use crate::desks::{Desk, Rectangle32, float_area};
use crate::grabs::Edges;
use crate::state::Comp;
pub use crate::titlebar::{Button, TITLE_H};
use crate::titlebar::{self, Fonts, Spec};

/// Vùng kéo đổi cỡ nằm ngoài mép khung chừng này pixel.
pub const RESIZE_OUT: i32 = 6;
/// Gần góc chừng này pixel thì kéo cả hai mép.
const CORNER: f64 = 18.0;
/// Mép trên thanh tiêu đề dày chừng này pixel cũng dùng để đổi cỡ.
const TOP_GRIP: f64 = 3.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Nút chuột trái (BTN_LEFT).
const BTN_LEFT: u32 = 0x110;

const BORDER_FOCUSED: [f32; 4] = [0x41 as f32 / 255.0, 0xc7 as f32 / 255.0, 0x7c as f32 / 255.0, 1.0];
const BORDER: [f32; 4] = [0x3a as f32 / 255.0, 0x3a as f32 / 255.0, 0x3a as f32 / 255.0, 1.0];

/// Màu xanh của theme với độ trong suốt `a` (màu đã nhân sẵn với độ trong suốt, như bộ vẽ cần).
const fn accent(a: f32) -> [f32; 4] {
    [0x41 as f32 / 255.0 * a, 0xc7 as f32 / 255.0 * a, 0x7c as f32 / 255.0 * a, a]
}
/// Khung xem trước khi kéo chạm mép: lùi vào chừng này pixel, viền dày chừng này.
const PREVIEW_INSET: i32 = 6;
const PREVIEW_LINE: i32 = 2;

/// Phần trang trí dưới con trỏ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecoHit {
    Title,
    Button(Button),
    Edge(Edges),
}

/// Thanh tiêu đề và viền của một cửa sổ, sẵn sàng để vẽ.
pub struct DecoFrame {
    pub window: Window,
    /// Khung (thanh tiêu đề + nội dung), pixel logic trên cả màn hình.
    pub frame: Rectangle32,
    pub maximized: bool,
    spec: Option<(Spec, u64)>,
    /// Ảnh thanh tiêu đề và kích thước của nó (pixel thật).
    pub title: Option<(MemoryRenderBuffer, (i32, i32))>,
    /// Viền trên, dưới, trái, phải.
    pub borders: [SolidColorBuffer; 4],
}

impl DecoFrame {
    fn new(window: Window) -> Self {
        Self {
            window,
            frame: Rectangle::default(),
            maximized: false,
            spec: None,
            title: None,
            borders: Default::default(),
        }
    }

    /// Vị trí (pixel logic, trên cả màn hình) của từng viền, cùng thứ tự với `borders`.
    pub fn border_rects(&self) -> [Rectangle32; 4] {
        let f = self.frame;
        let (x, y, w, h) = (f.loc.x, f.loc.y, f.size.w, f.size.h);
        [
            Rectangle::new((x - 1, y - 1).into(), (w + 2, 1).into()),
            Rectangle::new((x - 1, y + h).into(), (w + 2, 1).into()),
            Rectangle::new((x - 1, y).into(), (1, h).into()),
            Rectangle::new((x + w, y).into(), (1, h).into()),
        ]
    }
}

/// Khung xem trước ô cửa sổ sẽ được xếp vào khi thả chuột (kéo chạm mép màn hình).
#[derive(Default)]
pub struct SnapPreview {
    pub rect: Option<Rectangle32>,
    pub fill: SolidColorBuffer,
    /// Viền trên, dưới, trái, phải.
    pub lines: [SolidColorBuffer; 4],
}

impl SnapPreview {
    /// Vị trí (pixel logic, trên cả màn hình) của nền và từng viền.
    pub fn rects(&self) -> Option<(Rectangle32, [Rectangle32; 4])> {
        let r = self.rect?;
        let t = PREVIEW_LINE;
        let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
        let line = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        Some((
            line(x + t, y + t, w - 2 * t, h - 2 * t),
            [line(x, y, w, t), line(x, y + h - t, w, t), line(x, y + t, t, h - 2 * t), line(x + w - t, y + t, t, h - 2 * t)],
        ))
    }
}

#[derive(Default)]
pub struct Decorations {
    /// Nạp font lần đầu cần vẽ; `Some(None)` là đã thử mà không có font.
    fonts: Option<Option<Fonts>>,
    frames: HashMap<WinId, DecoFrame>,
    pub preview: SnapPreview,
    pub hover: Option<(WinId, DecoHit)>,
    pressed: Option<(WinId, Button)>,
    last_title_click: Option<(WinId, Instant)>,
}

impl Decorations {
    /// Thanh tiêu đề của cửa sổ `window`, nếu có.
    pub fn frame_for(&self, window: &Window) -> Option<&DecoFrame> {
        self.frames.values().find(|f| &f.window == window)
    }
}

/// Phần trang trí của khung `frame` dưới điểm `pos`. Điểm trong phần nội dung thì là của app.
fn frame_hit(frame: Rectangle32, pos: Point<f64, Logical>, maximized: bool) -> Option<DecoHit> {
    let (x0, y0) = (frame.loc.x as f64, frame.loc.y as f64);
    let (x1, y1) = (x0 + frame.size.w as f64, y0 + frame.size.h as f64);
    let (px, py) = (pos.x, pos.y);
    let inside = px >= x0 && px < x1 && py >= y0 && py < y1;
    let near = |a: f64, b: f64| (a - b).abs() < CORNER;
    if !maximized && !inside {
        let m = RESIZE_OUT as f64;
        if px >= x0 - m && px < x1 + m && py >= y0 - m && py < y1 + m {
            let (left, right, top, bottom) = (px < x0, px >= x1, py < y0, py >= y1);
            return Some(DecoHit::Edge(Edges {
                left: left || ((top || bottom) && near(px, x0)),
                right: right || ((top || bottom) && near(px, x1)),
                top: top || ((left || right) && near(py, y0)),
                bottom: bottom || ((left || right) && near(py, y1)),
            }));
        }
        return None;
    }
    if !inside || py >= y0 + TITLE_H as f64 {
        return None;
    }
    if !maximized && py < y0 + TOP_GRIP {
        return Some(DecoHit::Edge(Edges { top: true, left: near(px, x0), right: near(px, x1), bottom: false }));
    }
    Some(match titlebar::button_at(frame.size.w, px - x0) {
        Some(b) => DecoHit::Button(b),
        None => DecoHit::Title,
    })
}

impl Comp {
    /// Cửa sổ dùng thanh tiêu đề của compositor: đang ở Desktop 3 hoặc lớp nổi, và đã đồng ý để
    /// compositor vẽ viền (xdg-decoration).
    pub fn has_ssd(&self, id: WinId) -> bool {
        (self.desks.desk_of(id) == Some(Desk::Three) || self.desks.is_popup(id))
            && !self.desks.is_fullscreen(id)
            && self
                .desks
                .window(id)
                .and_then(|w| w.toplevel())
                .is_some_and(|t| t.with_pending_state(|s| s.decoration_mode == Some(DecorationMode::ServerSide)))
    }

    /// Phần compositor vẽ thêm phía trên nội dung của cửa sổ.
    pub fn deco_top(&self, id: WinId) -> i32 {
        if self.has_ssd(id) { TITLE_H } else { 0 }
    }

    /// Khung đang hiện của cửa sổ, theo vị trí và cỡ thật của nó.
    fn shown_frame(&self, id: WinId, window: &Window) -> Option<Rectangle32> {
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let top = self.deco_top(id);
        Some(Rectangle::new((loc.x, loc.y - top).into(), (size.w, size.h + top).into()))
    }

    /// Phần trang trí dưới con trỏ, theo đúng thứ tự chồng: nội dung của cửa sổ ở trên che thanh
    /// tiêu đề của cửa sổ ở dưới và ngược lại.
    pub fn deco_at(&self, pos: Point<f64, Logical>) -> Option<(WinId, DecoHit)> {
        let any_floating = self.desks.desk == Desk::Three || !self.desks.popups.is_empty();
        if self.lock.active() || !any_floating || self.top_layer_under(pos) {
            return None;
        }
        for window in self.space.elements().rev() {
            let Some(id) = self.desks.id_of_window(window) else { continue };
            if self.has_ssd(id) {
                let Some(frame) = self.shown_frame(id, window) else { continue };
                let maximized = self.desks.float_of(id).is_some_and(|f| f.is_maximized(id));
                if let Some(hit) = frame_hit(frame, pos, maximized) {
                    return Some((id, hit));
                }
                if frame.to_f64().contains(pos) {
                    return None; // nội dung của cửa sổ này
                }
            } else {
                let Some(loc) = self.space.element_location(window) else { continue };
                let origin = (loc - window.geometry().loc).to_f64();
                if window.surface_under(pos - origin, WindowSurfaceType::ALL).is_some() {
                    return None;
                }
            }
        }
        None
    }

    /// Bấm hoặc thả chuột. Trả về `true` nếu cú bấm rơi vào phần trang trí (compositor dùng nó).
    pub fn deco_button(&mut self, button: u32, state: ButtonState, serial: Serial) -> bool {
        let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) else { return false };
        match state {
            ButtonState::Pressed => {
                let Some((id, hit)) = self.deco_at(pos) else { return false };
                self.desks.focus(id);
                self.arrange();
                if button != BTN_LEFT {
                    return true;
                }
                match hit {
                    DecoHit::Title => {
                        let now = Instant::now();
                        let double = self
                            .decor
                            .last_title_click
                            .is_some_and(|(w, at)| w == id && now.duration_since(at) < DOUBLE_CLICK);
                        if double {
                            self.decor.last_title_click = None;
                            self.toggle_maximized(id);
                        } else {
                            self.decor.last_title_click = Some((id, now));
                            if let Some(start) = self.own_grab_start(button) {
                                self.start_move(id, start, serial);
                            }
                        }
                    }
                    DecoHit::Button(b) => self.decor.pressed = Some((id, b)),
                    DecoHit::Edge(edges) => {
                        if let Some(start) = self.own_grab_start(button) {
                            self.start_resize(id, edges, start, serial);
                        }
                    }
                }
                true
            }
            ButtonState::Released => {
                let Some((id, b)) = self.decor.pressed.take() else { return false };
                // Như mọi nút bấm: thả ra ngoài nút thì không làm gì.
                if self.deco_at(pos) == Some((id, DecoHit::Button(b))) {
                    match b {
                        Button::Minimize => {
                            if let Some(f) = self.desks.float_of_mut(id) {
                                f.minimize(id);
                            }
                            self.arrange();
                        }
                        Button::Maximize => self.toggle_maximized(id),
                        Button::Close => {
                            if let Some(t) = self.desks.window(id).and_then(|w| w.toplevel()) {
                                t.send_close();
                            }
                        }
                    }
                }
                true
            }
        }
    }

    fn toggle_maximized(&mut self, id: WinId) {
        let area = float_area(self.usable_rect());
        let Some(f) = self.desks.float_of_mut(id) else { return };
        let on = !f.is_maximized(id);
        f.set_maximized(id, on, area);
        self.arrange();
    }

    /// Chuẩn bị thanh tiêu đề và viền cho lần vẽ tới: chỉ vẽ lại ảnh khi tên, cỡ, trạng thái hay
    /// nút đang rê chuột đổi.
    pub fn prepare_decorations(&mut self) {
        let scale = self.main_output().map_or(1.0, |o| o.current_scale().fractional_scale());
        let focused = self.desks.focused();
        let mut wanted = Vec::new();
        if !self.lock.active() {
            // Cửa sổ tự do đang hiện: của Desktop 3 (khi đang xem nó), rồi lớp nổi.
            let mut ids = if self.desks.desk == Desk::Three { self.desks.floating.list() } else { Vec::new() };
            ids.extend(self.desks.popups.list());
            for id in ids {
                if !self.has_ssd(id) {
                    continue;
                }
                let Some(window) = self.desks.window(id).cloned() else { continue };
                let Some(frame) = self.shown_frame(id, &window) else { continue };
                let maximized = self.desks.float_of(id).is_some_and(|f| f.is_maximized(id));
                let spec = Spec {
                    title: window_title(&window),
                    width: frame.size.w,
                    focused: focused == Some(id),
                    maximized,
                    hover: match self.decor.hover {
                        Some((h, DecoHit::Button(b))) if h == id => Some(b),
                        _ => None,
                    },
                    pressed: self.decor.pressed.filter(|(p, _)| *p == id).map(|(_, b)| b),
                };
                wanted.push((id, window, frame, spec));
            }
        }

        // Khung xem trước ô sẽ xếp vào (đang kéo chạm mép màn hình).
        let area = float_area(self.usable_rect());
        self.decor.preview.rect = self.snap_preview.filter(|(id, _)| self.desks.is_floating(*id)).map(|(_, snap)| {
            let r = snap.rect(area);
            let i = PREVIEW_INSET;
            Rectangle::new((r.x + i, r.y + i).into(), ((r.w - 2 * i).max(1), (r.h - 2 * i).max(1)).into())
        });
        let preview = &mut self.decor.preview;
        if let Some((fill, lines)) = preview.rects() {
            preview.fill.update(fill.size, accent(0.16));
            for (buffer, rect) in preview.lines.iter_mut().zip(lines) {
                buffer.update(rect.size, accent(0.85));
            }
        }

        let Decorations { fonts, frames, .. } = &mut self.decor;
        frames.retain(|id, _| wanted.iter().any(|(w, ..)| w == id));
        for (id, window, frame, spec) in wanted {
            let focused = spec.focused;
            let entry = frames.entry(id).or_insert_with(|| DecoFrame::new(window.clone()));
            entry.window = window;
            entry.frame = frame;
            entry.maximized = spec.maximized;
            let key = (spec, scale.to_bits());
            if entry.spec.as_ref() != Some(&key) {
                let fonts = fonts.get_or_insert_with(Fonts::load).as_mut();
                let canvas = titlebar::draw(fonts, &key.0, scale as f32);
                let mut argb = Vec::with_capacity(canvas.pixels.len() / 3 * 4);
                for px in canvas.pixels.chunks_exact(3) {
                    argb.extend_from_slice(&[px[2], px[1], px[0], 0xff]);
                }
                let size = (canvas.width as i32, canvas.height as i32);
                let opaque = vec![Rectangle::from_size(size.into())];
                let buffer = MemoryRenderBuffer::from_slice(&argb, Fourcc::Argb8888, size, 1, Transform::Normal, Some(opaque));
                entry.title = Some((buffer, size));
                entry.spec = Some(key);
            }
            let color = if focused { BORDER_FOCUSED } else { BORDER };
            let rects = entry.border_rects();
            for (buffer, rect) in entry.borders.iter_mut().zip(rects) {
                buffer.update(rect.size, color);
            }
        }
    }
}

/// Tên cửa sổ, không có thì app_id.
fn window_title(window: &Window) -> String {
    let Some(toplevel) = window.toplevel() else { return String::new() };
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|d| {
                let d = d.lock().expect("khoá dữ liệu toplevel");
                d.title.clone().filter(|t| !t.is_empty()).or_else(|| d.app_id.clone()).unwrap_or_default()
            })
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(x: f64, y: f64, maximized: bool) -> Option<DecoHit> {
        let frame = Rectangle::new((100, 100).into(), (400, 300).into());
        frame_hit(frame, (x, y).into(), maximized)
    }

    #[test]
    fn hits_title_buttons_edges_and_content() {
        assert_eq!(hit(200.0, 110.0, false), Some(DecoHit::Title));
        assert_eq!(hit(495.0, 110.0, false), Some(DecoHit::Button(Button::Close)));
        assert_eq!(hit(200.0, 200.0, false), None, "nội dung là của app");
        assert_eq!(
            hit(97.0, 250.0, false),
            Some(DecoHit::Edge(Edges { left: true, ..Default::default() }))
        );
        assert_eq!(
            hit(503.0, 403.0, false),
            Some(DecoHit::Edge(Edges { right: true, bottom: true, ..Default::default() }))
        );
        // Mép trên thanh tiêu đề, gần góc trái: kéo cả mép trên lẫn mép trái.
        assert_eq!(
            hit(105.0, 101.0, false),
            Some(DecoHit::Edge(Edges { top: true, left: true, ..Default::default() }))
        );
        assert_eq!(hit(80.0, 250.0, false), None, "xa mép thì không phải của cửa sổ này");
        // Phóng to: không kéo mép được nữa.
        assert_eq!(hit(97.0, 250.0, true), None);
        assert_eq!(hit(200.0, 101.0, true), Some(DecoHit::Title));
    }
}
