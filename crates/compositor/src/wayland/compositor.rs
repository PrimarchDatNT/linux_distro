#![cfg(target_os = "linux")]
//! wl_compositor (bề mặt của app: mỗi lần app gửi khung mới), wl_shm (ảnh trong bộ nhớ chung),
//! wp_viewporter, wp_presentation.

use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::delegate_viewporter;
use smithay::reexports::wayland_server::protocol::{wl_buffer, wl_surface::WlSurface};
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::wayland::buffer::BufferHandler;
use smithay::reexports::calloop::Interest;
use smithay::wayland::compositor::{
    BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, add_blocker,
    add_pre_commit_hook, is_sync_subsurface, with_states,
};
use smithay::wayland::dmabuf::get_dmabuf;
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

    /// App gửi buffer GPU (dmabuf) mà GPU chưa vẽ xong: chưa nhận lần commit đó, chờ vẽ xong (như anvil,
    /// niri). Không có chốt này thì compositor dựng cảnh hay đưa thẳng buffer lên màn hình phải chờ GPU
    /// của app; app vẽ chậm (mpv toàn màn hình) là cả màn hình lỡ nhịp, con trỏ và cửa sổ khác cũng
    /// đứng theo. Có chốt thì màn hình giữ khung cũ của app thêm một nhịp, phần còn lại vẫn đúng nhịp.
    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _dh, surface| {
            let dmabuf = with_states(surface, |data| {
                data.cached_state.get::<SurfaceAttributes>().pending().buffer.as_ref().and_then(|b| match b {
                    BufferAssignment::NewBuffer(buffer) => get_dmabuf(buffer).cloned().ok(),
                    _ => None,
                })
            });
            let Some(dmabuf) = dmabuf else { return };
            let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) else { return };
            let Some(client) = surface.client() else { return };
            let ready = state.loop_handle.insert_source(source, move |_, _, data| {
                let dh = data.display_handle.clone();
                data.state.client_compositor_state(&client).blocker_cleared(&mut data.state, &dh);
                data.state.queue_redraw();
                Ok(())
            });
            if ready.is_ok() {
                add_blocker(surface, blocker);
            }
        });
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if let Some(icon) = self.dnd_icon.as_mut().filter(|i| i.surface == *surface) {
            icon.offset += take_buffer_delta(surface);
        }
        if !is_sync_subsurface(surface) {
            let root = root_surface(surface);
            if let Some(id) = self.desks.id_of(&root) {
                self.stats.commit(id);
                if let Some(w) = self.desks.window(id) {
                    w.on_commit();
                }
                self.reposition(id);
            }
            // Chép ảnh lên GPU đầu lần vẽ tới, gộp với các commit khác trước lần vẽ đó.
            self.backend.queue_import(&root);
        }
        self.handle_xdg_commit(surface);
        self.handle_layer_commit(surface);
        // Commit không chỉ tới lúc xử lý tin của app (sau đó vòng sự kiện tự hẹn vẽ lại): commit bị chốt
        // chờ GPU của app (`new_surface`) được áp dụng sau, từ nguồn sự kiện của chốt. Không hẹn vẽ ở
        // đây thì khung đó nằm chờ tới khi có gì khác đổi (rê chuột): video Brave đứng hình cả giây.
        self.queue_redraw();
    }
}

impl Comp {
    /// Bề mặt gốc `root` đang hiện trên màn hình: cửa sổ ở desktop đang xem (cửa sổ desktop khác bị
    /// gỡ khỏi `space`), thanh bar / lớp của một màn hình, hay menu bật lên. Chỉ những bề mặt này mới
    /// được nhập ảnh ngay lúc commit; app ẩn có vẽ cũng không tốn công chép ảnh.
    pub(crate) fn shown_on_screen(&self, root: &WlSurface) -> bool {
        let window = self.space.elements().any(|w| w.toplevel().is_some_and(|t| t.wl_surface() == root));
        window
            || self.popups.find_popup(root).is_some()
            || self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(root, WindowSurfaceType::TOPLEVEL).is_some())
    }
}

/// Độ dời app vừa đặt cho bề mặt (wl_surface.attach x, y hoặc wl_surface.offset), lấy ra để không
/// cộng hai lần.
pub(crate) fn take_buffer_delta(surface: &WlSurface) -> smithay::utils::Point<i32, smithay::utils::Logical> {
    with_states(surface, |states| states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take().unwrap_or_default())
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
