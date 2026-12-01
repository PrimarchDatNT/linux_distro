#![cfg(target_os = "linux")]
//! wl_output (màn hình cho app thấy), wp_fractional_scale (báo app tỉ lệ lẻ).

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::output::OutputHandler;
use smithay::delegate_output;

use smithay::delegate_fractional_scale;
use smithay::wayland::fractional_scale::FractionalScaleHandler;
use crate::state::Comp;
use crate::state::surface::root_surface;

impl OutputHandler for Comp {}
delegate_output!(Comp);

impl FractionalScaleHandler for Comp {
    /// App vừa xin nhận tỉ lệ lẻ cho một bề mặt: báo ngay tỉ lệ hiện tại.
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        if let Some(output) = self.output_of(&root_surface(&surface)) {
            crate::state::outputs::send_scale(&surface, &output);
        }
    }
}

delegate_fractional_scale!(Comp);
