#![cfg(target_os = "linux")]
//! Phần của `Comp` quanh mỗi khung hình, dùng chung cho mọi backend: hẹn vẽ lại, báo app vẽ khung
//! tiếp theo, chụp một màn hình.

use std::time::Duration;

use smithay::desktop::layer_map_for_output;
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::output::Output;

use crate::render::cursor::PointerLook;
use crate::render::elements::Scene;
use crate::state::Comp;

impl Comp {
    /// Báo các app đang hiện trên `output` được vẽ khung tiếp theo. Đang khoá thì chỉ báo cho
    /// chương trình khoá.
    pub fn send_frames(&self, output: &Output) {
        let now = self.start_time.elapsed();
        let primary = |_: &_, _: &_| Some(output.clone());
        if self.lock.active() {
            if let Some(surface) = self.lock.surface_on(output) {
                send_frames_surface_tree(surface.wl_surface(), output, now, Some(Duration::ZERO), primary);
            }
            return;
        }
        for window in self.space.elements() {
            window.send_frame(output, now, Some(Duration::ZERO), primary);
        }
        if let Some(icon) = &self.dnd_icon {
            send_frames_surface_tree(&icon.surface, output, now, Some(Duration::ZERO), primary);
        }
        for layer in layer_map_for_output(output).layers() {
            layer.send_frame(output, now, Some(Duration::ZERO), primary);
        }
    }
}

impl Comp {
    /// Có gì đó trên màn hình có thể đã đổi: hẹn vẽ lại mọi màn hình (xem `Backend::queue_redraw`).
    pub fn queue_redraw(&mut self) {
        self.backend.queue_redraw();
    }

    /// Cảnh hiện tại để vẽ.
    pub fn scene(&self) -> Scene<'_> {
        Scene { space: &self.space, lock: &self.lock, decor: &self.deco_cache, hide_bar: self.bar_hidden() }
    }

    /// Vẽ màn hình `output` vào một ảnh ẩn rồi đọc điểm ảnh ra (để chụp màn hình): rộng × cao
    /// pixel thật, mỗi điểm ảnh 4 byte R, G, B, A, dòng trên cùng trước. Giống hệt khung đang hiện,
    /// trừ vạch xanh trên khe; có con trỏ nếu `include_cursor`.
    pub fn render_output_pixels(&mut self, output: &Output, include_cursor: bool) -> Result<(i32, i32, Vec<u8>), String> {
        let pos = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        self.prepare_decorations();
        let pointer = PointerLook { status: &self.cursor_status, shape: self.cursor, pos, dnd_icon: self.dnd_icon.as_ref() };
        let scene = Scene { space: &self.space, lock: &self.lock, decor: &self.deco_cache, hide_bar: self.desks.shown_fullscreen().is_some() };
        self.backend.capture(output, &scene, include_cursor.then_some(&pointer))
    }
}
