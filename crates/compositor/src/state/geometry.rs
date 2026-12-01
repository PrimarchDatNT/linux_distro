#![cfg(target_os = "linux")]
//! Hình học của `Comp`: vùng màn hình (cả màn hình, phần còn trống sau thanh bar), bề mặt và cửa sổ
//! dưới một điểm, giữ con trỏ trong màn hình.


use layout::WinId;
use smithay::desktop::{WindowSurfaceType, layer_map_for_output};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::state::Comp;
use crate::state::desks::Rectangle32;

/// Một khe kéo được: giữa ô `index` và `index + 1` của nhóm `split`.

impl Comp {
    /// Vùng của màn hình đầu tiên.

    pub fn output_rect(&self) -> Rectangle32 {
        self.space
            .outputs()
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .unwrap_or_else(|| Rectangle::from_size((1280, 800).into()))
    }

    /// Vùng còn lại cho cửa sổ: màn hình trừ chỗ thanh bar (và bề mặt layer-shell khác) giữ riêng.

    pub fn usable_rect(&self) -> Rectangle32 {
        let out = self.output_rect();
        let Some(output) = self.space.outputs().next() else { return out };
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        if zone.size.w <= 0 || zone.size.h <= 0 {
            return out;
        }
        zone.loc += out.loc;
        zone
    }

    /// Giữ con trỏ trong phạm vi các màn hình (khi chuột di chuyển tương đối, trên phần cứng).

    pub fn clamp_to_outputs(&self, pos: Point<f64, Logical>) -> Point<f64, Logical> {
        let geos: Vec<Rectangle32> = self.space.outputs().filter_map(|o| self.space.output_geometry(o)).collect();
        if geos.is_empty() {
            return pos;
        }
        let max_x = geos.iter().map(|g| g.loc.x + g.size.w).max().unwrap_or(0) as f64;
        let x = pos.x.clamp(0.0, (max_x - 1.0).max(0.0));
        let max_y = geos
            .iter()
            .find(|g| (g.loc.x as f64..(g.loc.x + g.size.w) as f64).contains(&x))
            .map_or(geos[0].size.h, |g| g.loc.y + g.size.h) as f64;
        (x, pos.y.clamp(0.0, (max_y - 1.0).max(0.0))).into()
    }

    /// Có bề mặt layer-shell lớp Overlay/Top (thanh bar) dưới điểm `pos`.

    pub fn top_layer_under(&self, pos: Point<f64, Logical>) -> bool {
        let Some(output) = self.space.outputs().next() else { return false };
        let local = pos - self.output_rect().loc.to_f64();
        let layers = layer_map_for_output(output);
        let hide_bar = self.bar_hidden();
        layers.layer_under(Layer::Overlay, local).is_some()
            || layers.layer_under(Layer::Top, local).is_some_and(|l| !crate::render::elements::hidden_layer(l, hide_bar))
    }

    /// Thanh bar đang bị cửa sổ toàn màn hình che (không vẽ, không nhận chuột).

    pub fn bar_hidden(&self) -> bool {
        self.desks.shown_fullscreen().is_some()
    }

    /// Bề mặt dưới con trỏ: lớp Overlay/Top (thanh bar) trước, rồi cửa sổ, rồi lớp Bottom/Background.
    /// Đang khoá thì chỉ có bề mặt của chương trình khoá.

    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.lock.active() {
            return self.lock_surface_under(pos);
        }
        let output = self.space.outputs().next()?;
        let out_loc = self.output_rect().loc;
        let layers = layer_map_for_output(output);
        let local = pos - out_loc.to_f64();
        let hide_bar = self.bar_hidden();
        let in_layer = |layer_kind| {
            let layer = layers.layer_under(layer_kind, local).filter(|l| !crate::render::elements::hidden_layer(l, hide_bar))?;
            let loc = layers.layer_geometry(layer)?.loc;
            layer
                .surface_under(local - loc.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + loc + out_loc).to_f64()))
        };
        in_layer(Layer::Overlay)
            .or_else(|| in_layer(Layer::Top))
            .or_else(|| {
                self.space.element_under(pos).and_then(|(window, location)| {
                    window
                        .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                        .map(|(s, p)| (s, (p + location).to_f64()))
                })
            })
            .or_else(|| in_layer(Layer::Bottom))
            .or_else(|| in_layer(Layer::Background))
    }


    pub fn window_id_under(&self, pos: Point<f64, Logical>) -> Option<WinId> {
        if self.lock.active() {
            return None;
        }
        let (window, _) = self.space.element_under(pos)?;
        self.desks.id_of_window(window)
    }
}
