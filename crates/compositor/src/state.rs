#![cfg(target_os = "linux")]
//! Trạng thái của compositor và việc đặt cửa sổ lên màn hình.

use std::collections::HashSet;
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Instant;

use layout::WinId;
use smithay::desktop::{PopupManager, Space, Window, WindowSurfaceType, layer_map_for_output};
use smithay::input::{Seat, SeatState};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{EventLoop, Interest, LoopHandle, LoopSignal, Mode as LoopMode, PostAction};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Display, DisplayHandle};
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER};
use smithay::wayland::compositor::{CompositorClientState, CompositorState};
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::shell::wlr_layer::{Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shm::ShmState;
use smithay::wayland::socket::ListeningSocketSource;

use crate::LoopData;
use crate::desks::{Desks, Rectangle32};
use crate::ipc_server::Ipc;

/// Phím chính cho phím tắt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mod {
    Alt,
    Super,
}

pub struct Comp {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, LoopData>,
    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Comp>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,
    pub seat: Seat<Self>,

    pub desks: Desks,
    pub mod_key: Mod,
    pub ipc: Ipc,
}

impl Comp {
    pub fn new(event_loop: &mut EventLoop<'static, LoopData>, display: Display<Self>, mod_key: Mod) -> Self {
        let dh = display.handle();
        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);

        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        // Bàn phím và chuột luôn có. Compositor thật trên phần cứng sẽ theo dõi thiết bị cắm/rút.
        seat.add_keyboard(Default::default(), 200, 25).expect("tạo bàn phím");
        seat.add_pointer();

        let socket_name = Self::init_wayland_listener(display, event_loop);

        Self {
            start_time: Instant::now(),
            socket_name,
            display_handle: dh,
            loop_handle: event_loop.handle(),
            space: Space::default(),
            loop_signal: event_loop.get_signal(),
            compositor_state,
            xdg_shell_state,
            layer_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups: PopupManager::default(),
            seat,
            desks: Desks::new(),
            mod_key,
            ipc: Ipc::default(),
        }
    }

    fn init_wayland_listener(display: Display<Comp>, event_loop: &mut EventLoop<'static, LoopData>) -> OsString {
        let listening_socket = ListeningSocketSource::new_auto().expect("tạo socket Wayland");
        let socket_name = listening_socket.socket_name().to_os_string();
        let handle = event_loop.handle();
        handle
            .insert_source(listening_socket, |client_stream, _, data| {
                if let Err(e) = data.display_handle.insert_client(client_stream, Arc::new(ClientState::default())) {
                    eprintln!("Không nhận được client mới: {e}");
                }
            })
            .expect("đăng ký socket Wayland");
        handle
            .insert_source(Generic::new(display, Interest::READ, LoopMode::Level), |_, display, data| {
                // An toàn: display không bị huỷ trong lúc dispatch.
                unsafe {
                    display.get_mut().dispatch_clients(&mut data.state).expect("xử lý yêu cầu từ client");
                }
                Ok(PostAction::Continue)
            })
            .expect("đăng ký display");
        socket_name
    }

    /// Vùng của màn hình đầu tiên.
    pub fn output_rect(&self) -> Rectangle32 {
        self.space
            .outputs()
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .unwrap_or_else(|| Rectangle::from_size((1280, 800).into()))
    }

    /// Vùng còn lại cho cửa sổ: màn hình trừ chỗ thanh bar (và bề mặt layer-shell khác) giữ riêng.
    pub fn usable_rect(&self) -> Rectangle32 {
        let out = self.output_rect();
        let Some(output) = self.space.outputs().next() else { return out };
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        if zone.size.w <= 0 || zone.size.h <= 0 {
            return out;
        }
        zone.loc += out.loc;
        zone
    }

    /// Bề mặt dưới con trỏ: lớp Overlay/Top (thanh bar) trước, rồi cửa sổ, rồi lớp Bottom/Background.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.outputs().next()?;
        let out_loc = self.output_rect().loc;
        let layers = layer_map_for_output(output);
        let local = pos - out_loc.to_f64();
        let in_layer = |layer_kind| {
            let layer = layers.layer_under(layer_kind, local)?;
            let loc = layers.layer_geometry(layer)?.loc;
            layer
                .surface_under(local - loc.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + loc + out_loc).to_f64()))
        };
        in_layer(Layer::Overlay)
            .or_else(|| in_layer(Layer::Top))
            .or_else(|| {
                self.space.element_under(pos).and_then(|(window, location)| {
                    window
                        .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                        .map(|(s, p)| (s, (p + location).to_f64()))
                })
            })
            .or_else(|| in_layer(Layer::Bottom))
            .or_else(|| in_layer(Layer::Background))
    }

    pub fn window_id_under(&self, pos: Point<f64, Logical>) -> Option<WinId> {
        let (window, _) = self.space.element_under(pos)?;
        self.desks.id_of_window(window)
    }

    /// Đặt mọi cửa sổ theo mô hình hai desktop: hiện cửa sổ cần hiện ở đúng chỗ, báo kích thước
    /// cho app, ẩn phần còn lại, chuyển bàn phím sang cửa sổ đang chọn, rồi báo cho thanh bar.
    pub fn arrange(&mut self) {
        let usable = self.usable_rect();
        let visible = self.desks.visible(usable);
        let shown: HashSet<WinId> = visible.iter().map(|(id, _)| *id).collect();
        let hidden: Vec<Window> =
            self.desks.windows().filter(|(id, _)| !shown.contains(id)).map(|(_, w)| w.clone()).collect();
        for w in hidden {
            self.space.unmap_elem(&w);
        }

        let focused = self.desks.focused();
        for (id, rect) in visible {
            let Some(w) = self.desks.window(id).cloned() else { continue };
            w.set_activated(Some(id) == focused);
            if let Some(tl) = w.toplevel() {
                tl.with_pending_state(|s| {
                    s.size = Some(rect.size);
                    // Báo cho app biết nó đang được xếp sát cạnh: bỏ bóng đổ, bỏ bo góc.
                    for st in [
                        xdg_toplevel::State::TiledLeft,
                        xdg_toplevel::State::TiledRight,
                        xdg_toplevel::State::TiledTop,
                        xdg_toplevel::State::TiledBottom,
                    ] {
                        s.states.set(st);
                    }
                });
                // Lần configure đầu được gửi khi app commit lần đầu (xem handlers.rs).
                if tl.is_initial_configure_sent() {
                    tl.send_pending_configure();
                }
            }
            let loc = rect.loc - w.geometry().loc;
            self.space.map_element(w, loc, false);
        }

        let keyboard = self.seat.get_keyboard().expect("bàn phím");
        let target = focused
            .and_then(|id| self.desks.window(id))
            .and_then(|w| w.toplevel())
            .map(|t| t.wl_surface().clone());
        keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        self.broadcast();
    }

    /// Đặt lại vị trí một cửa sổ sau khi app commit (viền của app có thể đổi theo kích thước mới).
    pub fn reposition(&mut self, id: WinId) {
        let (Some(w), Some(rect)) = (self.desks.window(id).cloned(), self.desks.target(id)) else { return };
        if self.space.elements().any(|e| *e == w) {
            let loc = rect.loc - w.geometry().loc;
            self.space.map_element(w, loc, false);
        }
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
