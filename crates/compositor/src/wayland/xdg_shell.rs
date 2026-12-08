#![cfg(target_os = "linux")]
//! xdg-shell: cửa sổ (toplevel) và menu của app (popup); đặt cửa sổ vào desktop ở lần commit
//! đầu, cửa sổ nổi (hộp thoại, cỡ cố định), toàn màn hình, phóng to, kéo / đổi cỡ do app xin.

use smithay::desktop::{
    PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
};
use smithay::input::pointer::Focus;
use smithay::reexports::wayland_server::protocol::wl_output;
use smithay::input::Seat;
use smithay::reexports::wayland_server::protocol::wl_seat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::Serial;
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler, XdgShellState,
    XdgToplevelSurfaceData,
};
use smithay::delegate_xdg_shell;

use crate::state::desks::{Desk, float_area};
use crate::input::grabs::Edges;
use crate::state::Comp;
use layout::WinId;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;

// ----- xdg-shell -----

/// App xin thu nhỏ mà không thu nhỏ được: chờ chừng này (để trả lời `wl_display.sync` của nó trước)
/// rồi mới báo lại trạng thái.
const UNMINIMIZE_AFTER: std::time::Duration = std::time::Duration::from_millis(30);

impl XdgShellHandler for Comp {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    /// Cửa sổ cha đổi (`xdg_toplevel.set_parent`, hay qua xdg-foreign: hộp chọn tệp của portal mở
    /// cho cửa sổ của app khác): thành hộp thoại thì nổi lên ngay.
    fn parent_changed(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.desks.id_of(surface.wl_surface()) else { return };
        if self.desks.is_placed(id) {
            let configured = with_states(surface.wl_surface(), |states| {
                states.data_map.get::<XdgToplevelSurfaceData>().is_some_and(|d| d.lock().expect("khoá dữ liệu toplevel").initial_configure_sent)
            });
            self.float_if_dialog(id, &surface, configured);
        }
    }

    /// Cửa sổ mới: chỉ ghi nhận, xếp vào chỗ ở lần commit đầu (`handle_xdg_commit`), khi đã biết nó
    /// là hộp thoại, cửa sổ cỡ cố định hay xin toàn màn hình.
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.desks.add(Window::new_wayland_window(surface));
    }

    fn title_changed(&mut self, _surface: ToplevelSurface) {
        self.broadcast();
    }

    fn app_id_changed(&mut self, _surface: ToplevelSurface) {
        self.broadcast();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.desks.id_of(surface.wl_surface()) {
            self.stats.forget(id);
            if let Some(w) = self.desks.remove(id) {
                self.space.unmap_elem(&w);
            }
            self.arrange();
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    /// App mở menu (chuột phải, menu thả xuống) và xin giữ chuột/bàn phím: bấm ra ngoài thì
    /// menu đóng, phím đi vào menu. Làm theo anvil của Smithay.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        // Đang khoá: app không được giữ chuột hay bàn phím.
        if self.lock.active() {
            return;
        }
        let Some(seat) = Seat::<Self>::from_resource(&seat) else { return };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        // Gốc của menu phải là cửa sổ hoặc bề mặt layer-shell (thanh bar) mà compositor biết.
        let known = self.desks.id_of(&root).is_some()
            || self
                .space
                .outputs()
                .any(|o| layer_map_for_output(o).layer_for_surface(&root, WindowSurfaceType::TOPLEVEL).is_some());
        if !known {
            return;
        }
        let Ok(mut grab) = self.popups.grab_popup(root, kind, &seat, serial) else { return };

        if let Some(keyboard) = seat.get_keyboard() {
            // Bộ gõ đang giữ bàn phím (đang gõ trong ô nhập liệu) thì menu vẫn được giữ thay.
            if crate::state::arrange::grabbed_except_ime(&keyboard)
                && !(keyboard.has_grab(serial) || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    /// Người dùng kéo thanh tiêu đề do app vẽ: cửa sổ tự do (Desktop 3, lớp nổi) di chuyển theo
    /// chuột; ô ở Desktop 2 được kéo sang ô khác (thả vào giữa ô để đổi chỗ, sát mép để chia ô đó).
    /// Desktop 1 bỏ qua.
    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        if self.lock.active() {
            return;
        }
        let Some(id) = self.desks.id_of(surface.wl_surface()) else { return };
        let Some(start) = self.client_grab_start(&surface, serial) else { return };
        if self.desks.is_floating(id) {
            self.start_move(id, start, serial);
        } else if self.desks.can_drag_tile(id) {
            // Desktop 2: kéo thanh tiêu đề của app (Brave, app GTK…) để chuyển nó sang ô khác.
            self.start_tile_move(id, start, serial);
        }
    }

    /// Người dùng kéo mép cửa sổ do app vẽ (chỉ cửa sổ tự do).
    fn resize_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        let Some(id) = self.floating_id(&surface) else { return };
        let Some(start) = self.client_grab_start(&surface, serial) else { return };
        self.start_resize(id, Edges::from_xdg(edges), start, serial);
    }

    /// Nút phóng to hoặc bấm đúp thanh tiêu đề của app.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.set_maximized(&surface, true);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.set_maximized(&surface, false);
    }

    /// App xin toàn màn hình (video, F11 trong trình duyệt, lớp phủ chọn vùng của Spectacle…):
    /// phủ cả màn hình, che thanh bar, các cửa sổ khác của desktop tạm ẩn.
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<wl_output::WlOutput>) {
        self.set_fullscreen(&surface, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.set_fullscreen(&surface, false);
    }

    /// Nút thu nhỏ của app: cửa sổ ẩn, bấm tab trên thanh bar để hiện lại (chỉ cửa sổ tự do).
    /// Nút thu nhỏ của app. Không thu nhỏ được ở chỗ của nó (một ô ở Desktop 2, tab duy nhất ở
    /// Desktop 1) thì cửa sổ vẫn hiện, nhưng phải báo lại trạng thái: app tự coi mình đã thu nhỏ ngay
    /// khi xin. Chromium, Electron (Brave, Slack…) ngừng vẽ, trông như treo, cho tới khi nhận một
    /// configure có `activated` gửi *sau* khi compositor trả lời `wl_display.sync` mà nó gửi ngay sau
    /// `set_minimized` (configure tới trước đó bị coi là cũ). Nên hẹn gửi sau một chút.
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.desks.id_of(surface.wl_surface()) else { return };
        if self.desks.minimize(id) {
            self.arrange();
            return;
        }
        let timer = Timer::from_duration(UNMINIMIZE_AFTER);
        let res = self.loop_handle.insert_source(timer, move |_, _, _| {
            if surface.alive() {
                surface.send_configure();
            }
            TimeoutAction::Drop
        });
        if res.is_err() {
            eprintln!("Không hẹn được lần báo lại trạng thái cửa sổ.");
        }
    }
}

impl Comp {
    /// Cửa sổ tự do đang hiện ứng với `surface` (để kéo thả), khi không khoá màn hình.
    fn floating_id(&self, surface: &ToplevelSurface) -> Option<WinId> {
        if self.lock.active() {
            return None;
        }
        self.desks.id_of(surface.wl_surface()).filter(|&id| self.desks.is_floating(id))
    }

    fn set_fullscreen(&mut self, surface: &ToplevelSurface, on: bool) {
        let Some(id) = self.desks.id_of(surface.wl_surface()) else { return };
        if self.desks.set_fullscreen(id, on) {
            if !on {
                surface.with_pending_state(|s| {
                    s.states.unset(xdg_toplevel::State::Fullscreen);
                    s.fullscreen_output = None;
                });
            }
            self.arrange();
        }
        // Giao thức đòi một configure trả lời (cửa sổ đang ẩn ở desktop khác thì arrange không gửi).
        if surface.is_initial_configure_sent() {
            surface.send_pending_configure();
        }
    }

    fn set_maximized(&mut self, surface: &ToplevelSurface, on: bool) {
        if let Some(id) = self.desks.id_of(surface.wl_surface()) {
            let area = float_area(self.usable_rect());
            if !self.desks.is_placed(id) {
                // Xin trước lần commit đầu (app nhớ lần trước đang phóng to; app X11 ghi sẵn
                // `_NET_WM_STATE`, xwayland-satellite đi kèm TRE chuyển thành yêu cầu này): xếp ở
                // lần commit đầu (`handle_xdg_commit`).
                self.desks.maximize_on_place(id, on);
            } else if let Some(f) = self.desks.float_of_mut(id) {
                f.set_maximized(id, on, area);
                self.arrange();
            } else if self.desks.desk == Desk::Two && self.desks.tree.contains(id) && !self.lock.active() {
                // Nút phóng to (hay bấm đúp thanh tiêu đề) của app ở Desktop 2: ô của nó tạm chiếm
                // cả vùng, như `Super+F`. Nút thu lại thì về các ô như cũ.
                if on {
                    self.desks.focus(id);
                    self.desks.set_zoom(true);
                    self.arrange();
                } else if self.desks.zoomed() == Some(id) {
                    self.desks.set_zoom(false);
                    self.arrange();
                }
            }
        }
        // Giao thức đòi một configure trả lời, kể cả khi không đổi gì (Desktop 1, 2).
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }



}

delegate_xdg_shell!(Comp);


impl Comp {
    /// Cửa sổ đã xếp vào desktop mà giờ mới thành hộp thoại (có cửa sổ cha, hay cỡ cố định): đưa
    /// lên lớp nổi. `configured`: app đã nhận configure đầu, cần báo lại cỡ.
    fn float_if_dialog(&mut self, id: WinId, toplevel: &ToplevelSurface, configured: bool) {
        if self.desks.is_popup(id) {
            return;
        }
        let Some(why) = popup_reason(toplevel) else { return };
        if !self.desks.make_popup(id) {
            return;
        }
        eprintln!("Cửa sổ {} nổi trên mọi desktop ({why}).", crate::state::surface::toplevel_app_id(toplevel));
        // Bỏ cỡ và trạng thái xếp ô đã đặt khi cửa sổ còn ở desktop: app tự chọn cỡ.
        toplevel.with_pending_state(|s| {
            s.size = None;
            for st in [
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledRight,
                xdg_toplevel::State::TiledTop,
                xdg_toplevel::State::TiledBottom,
                xdg_toplevel::State::Maximized,
            ] {
                s.states.unset(st);
            }
        });
        // Lần commit này có thể đã kèm hình (GTK4 báo cỡ cố định cùng lúc): ghi cỡ và đặt chỗ
        // ngay, không thì cửa sổ ẩn chờ commit mới, còn app chờ được vẽ.
        self.reposition(id);
        self.arrange();
        if configured {
            toplevel.send_pending_configure();
        }
    }

    /// Gửi configure đầu tiên khi app commit lần đầu, và xử lý commit của popup.
    pub(super) fn handle_xdg_commit(&mut self, surface: &WlSurface) {
        let found = self.desks.id_of(surface).and_then(|id| Some((id, self.desks.window(id)?.toplevel()?.clone())));
        if let Some((id, toplevel)) = found {
            let initial_sent = with_states(surface, |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .map(|d| d.lock().expect("khoá dữ liệu toplevel").initial_configure_sent)
            });
            // Lần commit đầu: đã biết cửa sổ cha, cỡ tối thiểu/tối đa, có xin toàn màn hình không.
            // Hộp thoại, cửa sổ cỡ cố định lên lớp nổi; cửa sổ khác vào desktop đang xem.
            if !self.desks.is_placed(id) {
                let maximize = self.desks.is_fullscreen(id) && self.screen_sized_x11_window(&toplevel);
                if maximize {
                    eprintln!(
                        "Cửa sổ X11 {} mở đúng cỡ màn hình nhưng có viền: phóng to thay vì toàn màn hình.",
                        crate::state::surface::toplevel_app_id(&toplevel)
                    );
                    self.desks.set_fullscreen(id, false);
                    toplevel.with_pending_state(|s| {
                        s.states.unset(xdg_toplevel::State::Fullscreen);
                        s.fullscreen_output = None;
                    });
                }
                match popup_reason(&toplevel) {
                    Some(why) => {
                        self.desks.make_popup(id);
                        eprintln!("Cửa sổ {} nổi trên mọi desktop ({why}).", crate::state::surface::toplevel_app_id(&toplevel));
                    }
                    None if maximize => {
                        let usable = self.usable_rect();
                        self.desks.place_maximized(id, usable);
                    }
                    None => {
                        let usable = self.usable_rect();
                        self.desks.place(id, usable);
                    }
                }
                self.arrange();
            } else {
                // Cửa sổ cha và cỡ tối thiểu/tối đa có thể tới sau configure đầu (GTK4 báo cỡ cố
                // định sau), nên xét cả các lần commit sau.
                self.float_if_dialog(id, &toplevel, initial_sent == Some(true));
            }
            if initial_sent == Some(false) {
                // Kích thước đã được đặt sẵn trong pending state bởi Comp::arrange.
                toplevel.send_configure();
            }
        }

        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(xdg)) = self.popups.find_popup(surface) {
            if !xdg.is_initial_configure_sent() {
                // Configure đầu tiên luôn được phép nên không thể lỗi.
                xdg.send_configure().expect("configure đầu tiên của popup");
            }
        }
    }

    /// Cửa sổ X11 mà xwayland-satellite xin toàn màn hình chỉ vì nó mở đúng cỡ màn hình, dù app xin
    /// có viền (xem [`keeps_initial_fullscreen`]). Chỉ xét trước configure đầu tiên.
    fn screen_sized_x11_window(&self, toplevel: &ToplevelSurface) -> bool {
        let pid = crate::state::surface::client_pid(toplevel.wl_surface(), &self.display_handle);
        let from_x11 = pid.is_some() && pid == self.xwayland_pid;
        !keeps_initial_fullscreen(from_x11, super::decoration::wants_server_frame(toplevel))
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else { return };
        let Some(id) = self.desks.id_of(&root) else { return };
        let Some(window) = self.desks.window(id) else { return };
        let Some(window_geo) = self.space.element_geometry(window) else { return };
        let mut target = self.output_rect();
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

/// Giữ yêu cầu toàn màn hình mà cửa sổ gửi trước configure đầu tiên không. xwayland-satellite xin
/// toàn màn hình cho mọi cửa sổ X11 mở ra đúng cỡ màn hình (kiểu toàn màn hình của game X11 cũ: cửa
/// sổ không viền phủ kín màn hình). Nhưng app thường cũng có thể mở đúng cỡ màn hình (GridCraft mở
/// bằng cỡ màn hình làm cỡ mặc định), nên như KWin: cửa sổ X11 xin có viền (`server_frame`) thì không
/// phải toàn màn hình, compositor phóng to nó. App Wayland xin toàn màn hình từ đầu thì luôn giữ.
fn keeps_initial_fullscreen(from_x11: bool, server_frame: bool) -> bool {
    !(from_x11 && server_frame)
}

/// Cửa sổ nên nổi trên mọi desktop thay vì thành tab / ô: hộp thoại (có cửa sổ cha) hoặc cửa sổ
/// không đổi cỡ được (cỡ tối thiểu bằng cỡ tối đa, như JetBrains Toolbox, màn hình chờ). Sway, i3,
/// niri cũng cho các cửa sổ này nổi. Trả về lý do để ghi log.
fn popup_reason(toplevel: &ToplevelSurface) -> Option<&'static str> {
    if toplevel.parent().is_some() {
        return Some("hộp thoại");
    }
    let (min, max) = with_states(toplevel.wl_surface(), |states| {
        let mut guard = states.cached_state.get::<SurfaceCachedState>();
        let data = guard.current();
        (data.min_size, data.max_size)
    });
    (min.w > 0 && min.h > 0 && min == max).then_some("cỡ cố định")
}

#[cfg(test)]
mod tests {
    use super::keeps_initial_fullscreen;

    #[test]
    fn screen_sized_x11_window_with_a_frame_is_not_fullscreen() {
        assert!(!keeps_initial_fullscreen(true, true), "GridCraft: cửa sổ X11 có viền, cỡ màn hình");
        assert!(keeps_initial_fullscreen(true, false), "game X11 cũ: cửa sổ không viền phủ kín màn hình");
        assert!(keeps_initial_fullscreen(false, true), "app Wayland xin toàn màn hình từ đầu");
        assert!(keeps_initial_fullscreen(false, false));
    }
}
