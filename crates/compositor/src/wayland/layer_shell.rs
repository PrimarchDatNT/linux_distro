#![cfg(target_os = "linux")]
//! wlr-layer-shell: bề mặt neo vào cạnh màn hình (thanh bar, bảng của nó, hình nền…).

use smithay::desktop::{
    LayerSurface, WindowSurfaceType, layer_map_for_output,
};
use smithay::output::Output;
use smithay::reexports::wayland_server::protocol::wl_output;
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState,
};
use smithay::delegate_layer_shell;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::wayland::compositor::with_states;

use crate::state::Comp;

// ----- wlr-layer-shell (thanh bar) -----

impl WlrLayerShellHandler for Comp {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        wl_output: Option<wl_output::WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let layer = LayerSurface::new(surface, namespace);
        let Some(output) = wl_output.as_ref().and_then(Output::from_resource).or_else(|| self.space.outputs().next().cloned())
        else {
            // Chưa có màn hình nào (vừa rút màn hình duy nhất): chờ màn hình cắm vào.
            self.orphan_layers.push(layer);
            return;
        };
        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&layer) {
            eprintln!("Không đặt được bề mặt layer-shell: {e}");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        self.orphan_layers.retain(|l| l.layer_surface() != &surface);
        let found = self.space.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            layer.map(|l| (o.clone(), l))
        });
        if let Some((output, layer)) = found {
            layer_map_for_output(&output).unmap_layer(&layer);
            // Bar biến mất: trả lại chỗ nó giữ cho cửa sổ.
            self.arrange();
        }
    }
}

delegate_layer_shell!(Comp);

impl Comp {
    /// Bề mặt layer-shell commit: xếp lại các lớp, gửi configure đầu tiên, và nếu vùng giữ riêng
    /// thay đổi thì xếp lại cửa sổ.
    pub(super) fn handle_layer_commit(&mut self, surface: &WlSurface) {
        let Some(output) = self
            .space
            .outputs()
            .find(|o| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_some())
            .cloned()
        else {
            return;
        };
        let initial_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .map(|d| d.lock().expect("khoá dữ liệu layer").initial_configure_sent)
                .unwrap_or(true)
        });
        let (changed, is_bar) = {
            let mut map = layer_map_for_output(&output);
            let changed = map.arrange();
            let layer = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL);
            if !initial_sent {
                if let Some(layer) = layer {
                    layer.layer_surface().send_configure();
                }
            }
            (changed, layer.is_some_and(|l| l.namespace() == "bar"))
        };
        // Thanh bar vừa có khung đầu tiên: tới lượt các app tự khởi động.
        if is_bar && self.pending_autostart.is_some() && with_renderer_surface_state(surface, |s| s.buffer().is_some()).unwrap_or(false) {
            self.run_pending_autostart("Thanh bar hiện");
        }
        if changed {
            self.arrange();
        } else {
            // Bề mặt mới có thể xin giữ bàn phím (trung tâm điều khiển vừa mở).
            self.update_keyboard_focus();
        }
    }
}
