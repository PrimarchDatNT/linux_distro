#![cfg(target_os = "linux")]
//! xdg-decoration: ai vẽ thanh tiêu đề và viền của cửa sổ (app hay compositor).

use std::sync::Mutex;

use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::delegate_xdg_decoration;
use smithay::wayland::shell::xdg::ToplevelSurface;

use crate::state::Comp;

// ----- xdg-decoration -----

/// Ở Desktop 1 và 2, cửa sổ được xếp sát nhau và việc đóng cửa sổ đã có trên thanh bar, nên
/// compositor xin app đừng tự vẽ thanh tiêu đề và viền (chế độ "server-side"; compositor cũng không
/// vẽ viền). Một số app (GTK) vẫn tự vẽ, nhưng nhờ trạng thái "tiled" chúng bỏ bóng đổ và bo góc.
/// Ở Desktop 3 (cửa sổ tự do) compositor vẽ thanh tiêu đề cho các app này (`state::decor`).
///
/// App nói rõ muốn tự vẽ ("client-side": Chromium, Brave khi tắt "Use system title bar and borders",
/// app Electron có thanh tiêu đề riêng như VS Code) thì được tự vẽ, như KWin. Các app này vẫn tự vẽ
/// dù compositor trả lời "server-side", nên ép thì Desktop 3 có hai thanh tiêu đề chồng nhau.
impl XdgDecorationHandler for Comp {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.apply_decoration_mode(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecorationMode) {
        set_requested_mode(&toplevel, Some(mode));
        self.apply_decoration_mode(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        set_requested_mode(&toplevel, None);
        self.apply_decoration_mode(&toplevel);
    }
}

delegate_xdg_decoration!(Comp);

/// Chế độ app xin bằng `set_mode`, giữ trong dữ liệu của bề mặt (mất cùng cửa sổ). `None`: app để
/// compositor chọn.
#[derive(Default)]
struct RequestedMode(Mutex<Option<DecorationMode>>);

fn set_requested_mode(toplevel: &ToplevelSurface, mode: Option<DecorationMode>) {
    with_states(toplevel.wl_surface(), |states| {
        states.data_map.insert_if_missing_threadsafe(RequestedMode::default);
        if let Some(r) = states.data_map.get::<RequestedMode>() {
            *r.0.lock().expect("khoá chế độ viền") = mode;
        }
    });
}

fn requested_mode(toplevel: &ToplevelSurface) -> Option<DecorationMode> {
    with_states(toplevel.wl_surface(), |states| {
        states.data_map.get::<RequestedMode>().and_then(|r| *r.0.lock().expect("khoá chế độ viền"))
    })
}

/// App xin rõ compositor vẽ thanh tiêu đề và viền ("server-side").
pub(super) fn wants_server_frame(toplevel: &ToplevelSurface) -> bool {
    requested_mode(toplevel) == Some(DecorationMode::ServerSide)
}

/// Chế độ trả lời app: "client-side" nếu app xin tự vẽ, còn lại compositor lo viền (ở Desktop 1, 2
/// không có viền nào vì cửa sổ xếp sát nhau và đóng cửa sổ đã có trên bar; ở Desktop 3 compositor
/// vẽ thanh tiêu đề, `state::decor`).
fn decoration_mode(requested: Option<DecorationMode>) -> DecorationMode {
    match requested {
        Some(DecorationMode::ClientSide) => DecorationMode::ClientSide,
        _ => DecorationMode::ServerSide,
    }
}

impl Comp {
    fn apply_decoration_mode(&mut self, toplevel: &ToplevelSurface) {
        let mode = decoration_mode(requested_mode(toplevel));
        let old = toplevel.with_pending_state(|state| state.decoration_mode.replace(mode));
        if old != Some(mode) {
            // Ghi log khi app tự vẽ hoặc đổi chế độ giữa chừng (không ghi mỗi cửa sổ mới).
            if mode == DecorationMode::ClientSide || old.is_some() {
                eprintln!(
                    "Cửa sổ {}: {} vẽ thanh tiêu đề.",
                    crate::state::surface::toplevel_app_id(toplevel),
                    if mode == DecorationMode::ClientSide { "app tự" } else { "compositor" }
                );
            }
            // Đổi chế độ khi cửa sổ đã hiện (bật/tắt thanh tiêu đề hệ thống trong Brave): khung ở
            // Desktop 3 thêm / bớt thanh tiêu đề của compositor, báo lại cỡ cho app.
            if self.desks.id_of(toplevel.wl_surface()).is_some_and(|id| self.desks.is_placed(id)) {
                self.arrange();
            }
        }
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honours_client_side_request_only() {
        assert_eq!(decoration_mode(Some(DecorationMode::ClientSide)), DecorationMode::ClientSide);
        assert_eq!(decoration_mode(Some(DecorationMode::ServerSide)), DecorationMode::ServerSide);
        assert_eq!(decoration_mode(None), DecorationMode::ServerSide, "app để compositor chọn");
    }
}
