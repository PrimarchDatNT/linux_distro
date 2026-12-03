#![cfg(target_os = "linux")]
//! wl_compositor (bề mặt của app: mỗi lần app gửi khung mới), wl_shm (ảnh trong bộ nhớ chung),
//! wp_viewporter, wp_presentation.

use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::delegate_viewporter;
use smithay::reexports::wayland_server::protocol::{wl_buffer, wl_surface::WlSurface};
use smithay::reexports::wayland_server::Client;
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    CompositorClientState, CompositorHandler, CompositorState, is_sync_subsurface,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::{
    delegate_compositor, delegate_shm,
};

use smithay::desktop::{WindowSurfaceType, layer_map_for_output};

use crate::state::surface::root_surface;
use crate::state::{ClientState, Comp};

// ----- wl_compositor, wl_shm -----

impl CompositorHandler for Comp {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().expect("client có dữ liệu").compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let root = root_surface(surface);
            if let Some(id) = self.desks.id_of(&root) {
                self.stats.commit(id);
                if let Some(w) = self.desks.window(id) {
                    w.on_commit();
                }
                self.reposition(id);
            }
            if self.shown_on_screen(&root) {
                self.backend.import_surface(&root);
            }
        }
        self.handle_xdg_commit(surface);
        self.handle_layer_commit(surface);
    }
}

impl Comp {
    /// Bề mặt gốc `root` đang hiện trên màn hình: cửa sổ ở desktop đang xem (cửa sổ desktop khác bị
    /// gỡ khỏi `space`), thanh bar / lớp của một màn hình, hay menu bật lên. Chỉ những bề mặt này mới
    /// được nhập ảnh ngay lúc commit; app ẩn có vẽ cũng không tốn công chép ảnh.
    fn shown_on_screen(&self, root: &WlSurface) -> bool {
        let window = self.space.elements().any(|w| w.toplevel().is_some_and(|t| t.wl_surface() == root));
        window
            || self.popups.find_popup(root).is_some()
            || self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(root, WindowSurfaceType::TOPLEVEL).is_some())
    }
}

impl BufferHandler for Comp {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Comp {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Comp);
delegate_shm!(Comp);

// ----- wp_viewporter (app đặt cỡ hiện của bề mặt), wp_presentation (báo khung đã hiện lúc nào) -----

delegate_viewporter!(Comp);
smithay::delegate_presentation!(Comp);
