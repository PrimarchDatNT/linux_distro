#![cfg(target_os = "linux")]
//! Màn hình và tỉ lệ hiển thị (HiDPI).
//!
//! Bố cục luôn tính bằng pixel logic; tỉ lệ của màn hình đổi pixel logic ra pixel thật. Tỉ lệ lấy
//! từ cấu hình (`scale`, `scale.<tên màn hình>`), không có thì tự đoán theo cỡ và độ phân giải màn
//! hình (xem [`crate::domain::config::guess_scale`]). Đổi lúc đang chạy bằng Mod+Ctrl+= / - / 0.
//!
//! App được báo tỉ lệ theo hai đường: tỉ lệ lẻ qua wp_fractional_scale (GTK4, Qt6, Firefox,
//! Chromium, foot… vẽ sắc nét đúng tỉ lệ) và tỉ lệ nguyên qua wl_surface.preferred_buffer_scale
//! (app cũ vẽ ở tỉ lệ nguyên lớn hơn rồi compositor thu nhỏ lại).

use smithay::desktop::{LayerSurface, layer_map_for_output};
use smithay::utils::IsAlive;
use smithay::output::{Mode, Output, Scale};
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Transform;
use smithay::wayland::compositor::{
    SurfaceData, TraversalAction, send_surface_state, with_surface_tree_downward,
};
use smithay::wayland::fractional_scale::with_fractional_scale;

use crate::domain::config::{normalize_scale, step_scale};
use crate::state::desks::Rectangle32;
use crate::state::Comp;

/// Phím tắt đổi tỉ lệ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleStep {
    Up,
    Down,
    /// Về tỉ lệ trong cấu hình, hoặc tỉ lệ tự đoán.
    Reset,
}

fn apply(surface: &WlSurface, data: &SurfaceData, scale: Scale) {
    // Không báo phép xoay cho app: màn hình luôn đặt thẳng (Flipped180 của backend winit chỉ là
    // chuyện nội bộ của bộ vẽ).
    send_surface_state(surface, data, scale.integer_scale(), Transform::Normal);
    with_fractional_scale(data, |fs| fs.set_preferred_scale(scale.fractional_scale()));
}

/// Báo tỉ lệ của `output` cho bề mặt `surface` và các bề mặt con của nó.
pub fn send_scale(surface: &WlSurface, output: &Output) {
    let scale = output.current_scale();
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |s, data, _| apply(s, data, scale),
        |_, _, _| true,
    );
}

impl Comp {
    /// Màn hình chứa desktop: màn hình đầu tiên.
    pub fn main_output(&self) -> Option<Output> {
        self.space.outputs().next().cloned()
    }

    fn output_under_pointer(&self) -> Option<Output> {
        let pos = self.seat.get_pointer()?.current_location();
        self.space
            .outputs()
            .find(|o| self.space.output_geometry(o).is_some_and(|g| g.to_f64().contains(pos)))
            .cloned()
    }

    /// Tỉ lệ nên dùng cho `output`: trong cấu hình, không có thì tỉ lệ tự đoán lúc cắm màn hình.
    /// Màn hình mới (backend vừa dựng): tạo global cho app thấy, ghi tỉ lệ tự đoán `auto_scale`,
    /// đặt chế độ `mode` (chế độ màn hình đề nghị: `preferred`), hướng, tỉ lệ, và đặt bên phải các
    /// màn hình đã có (`outputs_changed` xếp lại theo cỡ logic). Trả về global và tỉ lệ đã chọn.
    pub fn add_output(&mut self, output: &Output, mode: Mode, preferred: Mode, transform: Transform, auto_scale: f64) -> (GlobalId, f64) {
        let global = output.create_global::<Comp>(&self.display_handle);
        self.auto_scale.insert(output.name(), auto_scale);
        let scale = normalize_scale(self.preferred_scale(output));
        let x = self.space.outputs().fold(0, |acc, o| acc + self.space.output_geometry(o).map_or(0, |g| g.size.w));
        output.set_preferred(preferred);
        output.change_current_state(Some(mode), Some(transform), Some(Scale::Fractional(scale)), Some((x, 0).into()));
        self.space.map_output(output, (x, 0));
        (global, scale)
    }

    pub fn preferred_scale(&self, output: &Output) -> f64 {
        let name = output.name();
        self.config.scale_for(&name).unwrap_or_else(|| self.auto_scale.get(&name).copied().unwrap_or(1.0))
    }

    pub fn set_output_scale(&mut self, output: &Output, scale: f64) {
        let scale = normalize_scale(scale);
        if (output.current_scale().fractional_scale() - scale).abs() < 1e-9 {
            return;
        }
        output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
        let size = self.space.output_geometry(output).map(|g| g.size).unwrap_or_default();
        eprintln!("Màn hình {}: tỉ lệ {scale} ({}×{} pixel logic)", output.name(), size.w, size.h);
        self.outputs_changed();
    }

    /// Mod+Ctrl+= / - / 0: đổi tỉ lệ của màn hình đang có con trỏ.
    pub fn change_scale(&mut self, step: ScaleStep) {
        let Some(output) = self.output_under_pointer().or_else(|| self.main_output()) else { return };
        let current = output.current_scale().fractional_scale();
        let next = match step {
            ScaleStep::Up => step_scale(current, true),
            ScaleStep::Down => step_scale(current, false),
            ScaleStep::Reset => self.preferred_scale(&output),
        };
        self.set_output_scale(&output, next);
    }

    /// Sau khi cắm/rút màn hình hoặc đổi tỉ lệ: xếp các màn hình thành một hàng ngang theo cỡ
    /// logic, xếp lại thanh bar và cửa sổ, báo cỡ và tỉ lệ mới cho mọi app, rồi vẽ lại.
    /// Màn hình `output` sắp bị bỏ: gỡ các bề mặt layer-shell trên nó, chờ đặt lại.
    pub fn orphan_layers_of(&mut self, output: &Output) {
        let mut map = layer_map_for_output(output);
        let layers: Vec<LayerSurface> = map.layers().cloned().collect();
        for layer in &layers {
            map.unmap_layer(layer);
        }
        self.orphan_layers.extend(layers);
    }

    /// Đặt các bề mặt layer-shell đang chờ lên màn hình chính (nếu đã có màn hình).
    pub fn place_orphan_layers(&mut self) {
        if self.orphan_layers.is_empty() {
            return;
        }
        let Some(output) = self.main_output() else { return };
        let mut map = layer_map_for_output(&output);
        for layer in std::mem::take(&mut self.orphan_layers).into_iter().filter(|l| l.alive()) {
            eprintln!("Đặt lại bề mặt layer-shell \"{}\" lên màn hình {}.", layer.namespace(), output.name());
            if let Err(e) = map.map_layer(&layer) {
                eprintln!("Không đặt lại được bề mặt layer-shell: {e}");
            }
        }
    }

    pub fn outputs_changed(&mut self) {
        self.place_orphan_layers();
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let mut x = 0;
        for o in &outputs {
            if o.current_location() != (x, 0).into() {
                o.change_current_state(None, None, None, Some((x, 0).into()));
            }
            if self.space.output_geometry(o).is_none_or(|g| g.loc != (x, 0).into()) {
                self.space.map_output(o, (x, 0));
            }
            x += self.space.output_geometry(o).map_or(0, |g: Rectangle32| g.size.w);
            layer_map_for_output(o).arrange();
        }
        self.resize_lock_surfaces();
        self.check_lock_confirmed();
        self.arrange();
        self.queue_redraw();
    }

    /// Báo tỉ lệ cho mọi bề mặt: cửa sổ (cả cửa sổ đang ẩn, để lúc hiện đã đúng tỉ lệ) kèm menu
    /// của chúng, thanh bar, bề mặt khoá. App chỉ nhận tin khi tỉ lệ thật sự đổi.
    pub fn refresh_scales(&self) {
        if let Some(main) = self.main_output() {
            let scale = main.current_scale();
            for (_, w) in self.desks.windows() {
                w.with_surfaces(|s, d| apply(s, d, scale));
            }
        }
        for o in self.space.outputs() {
            let scale = o.current_scale();
            for layer in layer_map_for_output(o).layers() {
                layer.with_surfaces(|s, d| apply(s, d, scale));
            }
        }
        for (o, s) in self.lock.surfaces() {
            send_scale(s.wl_surface(), o);
        }
    }

    /// Màn hình của một bề mặt gốc: bề mặt khoá và thanh bar nằm trên màn hình riêng của chúng,
    /// còn lại (cửa sổ, menu) nằm trên màn hình desktop.
    pub(crate) fn output_of(&self, root: &WlSurface) -> Option<Output> {
        if let Some((o, _)) = self.lock.surfaces().find(|(_, s)| s.wl_surface() == root) {
            return Some(o.clone());
        }
        self.space
            .outputs()
            .find(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(root, smithay::desktop::WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned()
            .or_else(|| self.main_output())
    }
}
