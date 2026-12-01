#![cfg(target_os = "linux")]
//! xdg-decoration: ai vẽ thanh tiêu đề và viền của cửa sổ (app hay compositor).

use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::delegate_xdg_decoration;
use smithay::wayland::shell::xdg::ToplevelSurface;

use crate::state::Comp;

// ----- xdg-decoration -----

/// Ở Desktop 1 và 2, cửa sổ được xếp sát nhau và việc đóng cửa sổ đã có trên thanh bar, nên
/// compositor xin app đừng tự vẽ thanh tiêu đề và viền (chế độ "server-side"; compositor cũng không
/// vẽ viền). Một số app (GTK) vẫn tự vẽ, nhưng nhờ trạng thái "tiled" chúng bỏ bóng đổ và bo góc.
/// Ở Desktop 3 (cửa sổ tự do) compositor vẽ thanh tiêu đề cho các app này (`state::decor`).
impl XdgDecorationHandler for Comp {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.apply_decoration_mode(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        self.apply_decoration_mode(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.apply_decoration_mode(&toplevel);
    }
}

delegate_xdg_decoration!(Comp);

impl Comp {
    /// Luôn xin app để compositor lo viền: ở Desktop 1, 2 không có viền nào (cửa sổ xếp sát nhau,
    /// đóng cửa sổ đã có trên bar); ở Desktop 3 compositor vẽ thanh tiêu đề (`state::decor`).
    fn decoration_mode(&self, _toplevel: &ToplevelSurface) -> DecorationMode {
        DecorationMode::ServerSide
    }

    fn apply_decoration_mode(&self, toplevel: &ToplevelSurface) {
        let mode = self.decoration_mode(toplevel);
        toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}
