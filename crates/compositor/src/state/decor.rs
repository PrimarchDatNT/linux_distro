#![cfg(target_os = "linux")]
//! Thanh tiêu đề và viền do compositor vẽ cho cửa sổ tự do ở Desktop 3.
//!
//! - Chỉ vẽ cho app đã đồng ý để compositor lo viền (xdg-decoration "server-side": foot,
//!   alacritty, kitty, app Qt, Chromium bật thanh tiêu đề hệ thống…). App tự vẽ thanh tiêu đề (GTK,
//!   Firefox, hay xin "client-side" như Chromium, Brave mặc định, Electron) giữ thanh của nó.
//! - Khung của một cửa sổ = thanh tiêu đề cao [`TITLE_H`] + phần nội dung của app. Mô hình
//!   `layout::Floating` tính theo khung; app chỉ được báo cỡ phần nội dung.
//! - Kéo thanh tiêu đề để di chuyển, bấm đúp để phóng to / thu về; ba nút thu nhỏ, phóng to, đóng;
//!   kéo vùng [`RESIZE_OUT`] px ngoài mép khung (hoặc mép trên thanh tiêu đề) để đổi cỡ.
//! - Viền 1 px quanh khung: xanh khi cửa sổ đang chọn, xám khi không; cửa sổ phóng to không có viền.
//! - Desktop 2: viền màu nhấn quanh ô đang chọn (trong khe giữa các ô), khung xem trước chỗ thả khi
//!   kéo một ô sang chỗ khác.

use std::time::{Duration, Instant};

use layout::WinId;
use smithay::backend::input::ButtonState;
use smithay::desktop::{Window, WindowSurfaceType};
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::utils::{Logical, Point, Rectangle, Serial};

use platform::input::BTN_LEFT;

use crate::state::desks::{Desk, Rectangle32, float_area, to_rect};
use crate::input::grabs::Edges;
use crate::state::Comp;
pub use crate::ui::titlebar::{Button, TITLE_H};
use crate::state::surface::title_or_app_id;
use crate::ui::titlebar::{self, Spec};

/// Vùng kéo đổi cỡ nằm ngoài mép khung chừng này pixel.
pub const RESIZE_OUT: i32 = 6;
/// Gần góc chừng này pixel thì kéo cả hai mép.
const CORNER: f64 = 18.0;
/// Mép trên thanh tiêu đề dày chừng này pixel cũng dùng để đổi cỡ.
const TOP_GRIP: f64 = 3.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Khung xem trước khi kéo chạm mép: lùi vào chừng này pixel.
const PREVIEW_INSET: i32 = 6;
/// Viền quanh ô đang chọn ở Desktop 2 dày chừng này pixel (mỏng hơn nếu khe giữa các ô hẹp hơn).
const TILE_RING: i32 = 2;

/// Phần trang trí đang rê chuột, đang bấm (thanh tiêu đề và viền vẽ ở `render::decorations`).
#[derive(Default)]
pub struct DecorUi {
    pub hover: Option<(WinId, DecoHit)>,
    pressed: Option<(WinId, Button)>,
    last_title_click: Option<(WinId, Instant)>,
}

/// Phần trang trí dưới con trỏ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecoHit {
    Title,
    Button(Button),
    Edge(Edges),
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
                    title: title_or_app_id(&window),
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
        let preview = self.snap_preview.filter(|(id, _)| self.desks.is_floating(*id)).map(|(_, snap)| {
            let r = snap.rect(area);
            let i = PREVIEW_INSET;
            Rectangle::new((r.x + i, r.y + i).into(), ((r.w - 2 * i).max(1), (r.h - 2 * i).max(1)).into())
        });
        self.deco_cache.update(wanted, preview, scale);

        // Desktop 2: viền quanh ô đang chọn, khung xem trước chỗ thả khi kéo một ô.
        let ring = self.tile_ring();
        let drop = self.tile_drop.filter(|(id, _)| self.desks.can_drag_tile(*id)).map(|(_, d)| {
            let r = to_rect(d.rect);
            let i = PREVIEW_INSET;
            Rectangle::new((r.loc.x + i, r.loc.y + i).into(), ((r.size.w - 2 * i).max(1), (r.size.h - 2 * i).max(1)).into())
        });
        self.deco_cache.update_tiles(ring, drop);
    }

    /// Viền quanh ô đang chọn ở Desktop 2: cửa sổ, ô của nó, độ dày (nằm trong khe giữa các ô, nên
    /// không dày hơn khe). Chỉ khi có từ hai ô trở lên, bàn phím đang ở một ô, không phóng to tạm,
    /// không có cửa sổ toàn màn hình.
    fn tile_ring(&self) -> Option<(Window, Rectangle32, i32)> {
        let d = &self.desks;
        if self.lock.active() || d.desk != Desk::Two || d.zoomed().is_some() || d.shown_fullscreen().is_some() {
            return None;
        }
        let id = d.focused().filter(|&id| d.tree.contains(id))?;
        if d.tree.leaves().len() < 2 {
            return None;
        }
        let t = TILE_RING.min(d.tree.params.gap as i32);
        if t <= 0 {
            return None;
        }
        Some((d.window(id)?.clone(), d.target(id)?, t))
    }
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
