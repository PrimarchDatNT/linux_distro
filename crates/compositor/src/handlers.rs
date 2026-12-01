#![cfg(target_os = "linux")]
//! Các giao thức Wayland: compositor, shm, xdg-shell (cửa sổ và popup), seat, clipboard, output.

use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::desktop::{
    LayerSurface, PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
};
use smithay::input::pointer::Focus;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::delegate_xdg_decoration;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::desktop::PopupManager;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::input_method::{InputMethodHandler, PopupSurface as ImePopupSurface};
use smithay::{
    delegate_dmabuf, delegate_input_method_manager, delegate_text_input_manager, delegate_viewporter,
    delegate_virtual_keyboard_manager,
};
use smithay::output::Output;
use smithay::reexports::wayland_server::protocol::wl_output;
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState,
};
use smithay::delegate_layer_shell;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::wl_seat;
use smithay::reexports::wayland_server::protocol::{wl_buffer, wl_surface::WlSurface};
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::Serial;
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface, with_states,
};
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler, set_data_device_focus,
};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler, XdgShellState,
    XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::{
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm, delegate_xdg_shell,
};

use crate::desks::{Desk, float_area};
use crate::grabs::Edges;
use crate::state::{ClientState, Comp};
use layout::WinId;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;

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
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(id) = self.desks.id_of(&root) {
                self.stats.commit(id);
                if let Some(w) = self.desks.window(id) {
                    w.on_commit();
                }
                self.reposition(id);
            }
        }
        self.handle_xdg_commit(surface);
        self.handle_layer_commit(surface);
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

// ----- xdg-shell -----

impl XdgShellHandler for Comp {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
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
            if crate::state::grabbed_except_ime(&keyboard)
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

    /// Người dùng kéo thanh tiêu đề do app vẽ. Chỉ cửa sổ tự do (Desktop 3) mới di chuyển được;
    /// ở Desktop 1 và 2 compositor xếp cửa sổ nên bỏ qua.
    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        let Some(id) = self.floating_id(&surface) else { return };
        let Some(start) = self.client_grab_start(&surface, serial) else { return };
        self.start_move(id, start, serial);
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
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.desks.id_of(surface.wl_surface()) else { return };
        if let Some(f) = self.desks.float_of_mut(id) {
            f.minimize(id);
            self.arrange();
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
            if let Some(f) = self.desks.float_of_mut(id) {
                f.set_maximized(id, on, area);
                self.arrange();
            }
        }
        // Giao thức đòi một configure trả lời, kể cả khi không đổi gì (Desktop 1, 2).
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    /// Chuyển cửa sổ sang desktop `to`.
    pub fn move_window(&mut self, id: WinId, to: Desk) {
        let usable = self.usable_rect();
        self.desks.move_to(id, to, usable);
    }

    /// Luôn xin app để compositor lo viền: ở Desktop 1, 2 không có viền nào (cửa sổ xếp sát nhau,
    /// đóng cửa sổ đã có trên bar); ở Desktop 3 compositor vẽ thanh tiêu đề (decor.rs).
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

delegate_xdg_shell!(Comp);

// ----- xdg-decoration -----

/// Ở Desktop 1 và 2, cửa sổ được xếp sát nhau và việc đóng cửa sổ đã có trên thanh bar, nên
/// compositor xin app đừng tự vẽ thanh tiêu đề và viền (chế độ "server-side"; compositor cũng không
/// vẽ viền). Một số app (GTK) vẫn tự vẽ, nhưng nhờ trạng thái "tiled" chúng bỏ bóng đổ và bo góc.
/// Ở Desktop 3 (cửa sổ tự do) compositor vẽ thanh tiêu đề cho các app này (decor.rs).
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
    /// Gửi configure đầu tiên khi app commit lần đầu, và xử lý commit của popup.
    fn handle_xdg_commit(&mut self, surface: &WlSurface) {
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
                match popup_reason(&toplevel) {
                    Some(why) => {
                        self.desks.make_popup(id);
                        eprintln!("Cửa sổ {} nổi trên mọi desktop ({why}).", toplevel_app_id(&toplevel));
                    }
                    None => {
                        let usable = self.usable_rect();
                        self.desks.place(id, usable);
                    }
                }
                self.arrange();
            } else if !self.desks.is_popup(id) {
                // Cửa sổ cha và cỡ tối thiểu/tối đa có thể tới sau configure đầu (GTK4 báo cỡ cố
                // định sau), nên xét cả các lần commit sau.
                if let Some(why) = popup_reason(&toplevel) {
                    if self.desks.make_popup(id) {
                        eprintln!("Cửa sổ {} nổi trên mọi desktop ({why}).", toplevel_app_id(&toplevel));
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
                        // Lần commit này có thể đã kèm hình (GTK4 báo cỡ cố định cùng lúc): ghi cỡ và
                        // đặt chỗ ngay, không thì cửa sổ ẩn chờ commit mới, còn app chờ được vẽ.
                        self.reposition(id);
                        self.arrange();
                        if initial_sent == Some(true) {
                            toplevel.send_pending_configure();
                        }
                    }
                }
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

pub fn toplevel_app_id(toplevel: &ToplevelSurface) -> String {
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| d.lock().expect("khoá dữ liệu toplevel").app_id.clone())
            .unwrap_or_default()
    })
}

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
        let Some(output) = wl_output.as_ref().and_then(Output::from_resource).or_else(|| self.space.outputs().next().cloned())
        else {
            return;
        };
        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            eprintln!("Không đặt được bề mặt layer-shell: {e}");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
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
    fn handle_layer_commit(&mut self, surface: &WlSurface) {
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
        let changed = {
            let mut map = layer_map_for_output(&output);
            let changed = map.arrange();
            if !initial_sent {
                if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                    layer.layer_surface().send_configure();
                }
            }
            changed
        };
        if changed {
            self.arrange();
        } else {
            // Bề mặt mới có thể xin giữ bàn phím (trung tâm điều khiển vừa mở).
            self.update_keyboard_focus();
        }
    }
}

// ----- wl_seat, clipboard, output -----

impl SeatHandler for Comp {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Comp> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: smithay::input::pointer::CursorImageStatus) {
        self.cursor_status = image;
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

delegate_seat!(Comp);

impl SelectionHandler for Comp {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Comp {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Comp {}
impl ServerDndGrabHandler for Comp {}

delegate_data_device!(Comp);

impl OutputHandler for Comp {}
delegate_output!(Comp);

// ----- dmabuf: app gửi ảnh nằm sẵn trên GPU (chỉ khi chạy trên phần cứng) -----

impl DmabufHandler for Comp {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf.as_mut().expect("chỉ có global dmabuf khi chạy trên phần cứng").0
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        if self.udev.as_mut().is_some_and(|u| u.import_dmabuf(&dmabuf)) {
            let _ = notifier.successful::<Comp>();
        } else {
            notifier.failed();
        }
    }
}

delegate_dmabuf!(Comp);

// ----- gõ tiếng Việt: text-input (app) và input-method (bộ gõ như fcitx5) -----

impl InputMethodHandler for Comp {
    fn new_popup(&mut self, surface: ImePopupSurface) {
        if let Err(e) = self.popups.track_popup(PopupKind::from(surface)) {
            eprintln!("Không hiện được cửa sổ gợi ý của bộ gõ: {e}");
        }
    }

    fn popup_repositioned(&mut self, _surface: ImePopupSurface) {}

    fn dismiss_popup(&mut self, surface: ImePopupSurface) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.desks
            .id_of(parent)
            .and_then(|id| self.desks.window(id))
            .and_then(|w| self.space.element_geometry(w))
            .unwrap_or_default()
    }
}

delegate_input_method_manager!(Comp);
delegate_text_input_manager!(Comp);
delegate_virtual_keyboard_manager!(Comp);
delegate_viewporter!(Comp);
smithay::delegate_presentation!(Comp);
