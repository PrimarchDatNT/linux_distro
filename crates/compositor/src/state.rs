#![cfg(target_os = "linux")]
//! Trạng thái của compositor và việc đặt cửa sổ lên màn hình.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Instant;

use layout::{Dir, NodeId, WinId};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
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
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::input::pointer::CursorImageStatus;
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufState};
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::idle_inhibit::IdleInhibitManagerState;
use smithay::input::keyboard::KeyboardHandle;
use smithay::wayland::input_method::{InputMethodKeyboardGrab, InputMethodManagerState};
use smithay::wayland::virtual_keyboard::VirtualKeyboardManagerState;
use smithay::wayland::xdg_activation::XdgActivationState;
use smithay::wayland::session_lock::SessionLockManagerState;
use smithay::wayland::text_input::TextInputManagerState;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::shm::ShmState;
use smithay::wayland::socket::ListeningSocketSource;

use crate::LoopData;
use crate::config::Config;
use crate::decor::{DecoHit, Decorations};
use crate::desks::{Desk, Desks, Rectangle32, float_area, tile_area};
use crate::ipc_server::Ipc;
use crate::lock::{Lock, LockCommand};

/// Phím chính cho phím tắt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mod {
    Alt,
    Super,
}

/// Hình con trỏ compositor muốn hiện (khi chuột không nằm trên app). Backend winit đổi con trỏ
/// của cửa sổ theo giá trị này; backend phần cứng vẽ hình tương ứng trong theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Default,
    /// Mũi tên co giãn trái/phải (khe giữa hai ô đặt cạnh nhau).
    ResizeH,
    /// Mũi tên co giãn trên/dưới (khe giữa hai ô xếp chồng).
    ResizeV,
    /// Đang kéo di chuyển cửa sổ tự do.
    Move,
    /// Đang kéo góc trên trái hoặc dưới phải.
    ResizeNwse,
    /// Đang kéo góc trên phải hoặc dưới trái.
    ResizeNesw,
}

/// Một khe kéo được: giữa ô `index` và `index + 1` của nhóm `split`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DividerRef {
    pub split: NodeId,
    pub index: usize,
    pub dir: Dir,
}

/// Màu vạch trên khe khi rê chuột hoặc đang kéo (xanh lá #41C77C của theme).
const ACCENT: [f32; 4] = [0x41 as f32 / 255.0, 0xc7 as f32 / 255.0, 0x7c as f32 / 255.0, 1.0];
/// Vạch chừa ra chừng này ở mỗi đầu khe.
const LINE_INSET: f32 = 28.0;

/// Giữ phím bao lâu thì bắt đầu lặp, và lặp bao nhiêu lần mỗi giây (gửi cho app, và dùng cho phím
/// âm lượng / độ sáng compositor tự lặp).
pub const REPEAT_DELAY_MS: u64 = 200;
pub const REPEAT_RATE: u64 = 25;

pub struct Comp {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, LoopData>,
    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Comp>,
    pub data_device_state: DataDeviceState,
    pub session_lock_state: SessionLockManagerState,
    pub popups: PopupManager,
    pub seat: Seat<Self>,

    pub config: Config,
    /// Tỉ lệ tự đoán cho từng màn hình (theo tên), dùng khi cấu hình không đặt tỉ lệ.
    pub auto_scale: HashMap<String, f64>,
    pub lock: Lock,

    pub desks: Desks,
    pub mod_key: Mod,
    pub ipc: Ipc,

    /// Khe đang được kéo.
    pub drag: Option<DividerRef>,
    /// Khe đang nằm dưới con trỏ.
    pub hover_divider: Option<DividerRef>,
    pub cursor: CursorShape,
    /// Lần bấm khe gần nhất, để nhận ra bấm đúp.
    pub last_divider_click: Option<(DividerRef, Instant)>,
    /// Cú bấm vừa rồi do compositor dùng (bấm vào khe), nên lần thả nút cũng không gửi cho app.
    pub swallow_release: bool,
    /// Phím âm lượng / độ sáng đang giữ và lặp lại.
    pub media_repeat: Option<crate::media::Repeat>,
    /// Đang giữ phím Super mà chưa bấm phím, nút chuột nào khác.
    pub super_alone: bool,
    /// Vừa thả phím Super bấm một mình: báo bar mở menu ứng dụng.
    pub launcher_request: bool,
    /// Hình con trỏ trong lúc kéo cửa sổ tự do (ưu tiên hơn hình theo khe).
    pub grab_cursor: Option<CursorShape>,
    /// Cửa sổ tự do đang được kéo đổi cỡ.
    pub resizing: Option<WinId>,
    /// Đang kéo cửa sổ chạm mép màn hình: ô nó sẽ được xếp vào khi thả chuột.
    pub snap_preview: Option<(WinId, layout::Snap)>,
    /// Đã hẹn xếp lại cửa sổ ở vòng sự kiện tới (xem `arrange_soon`).
    arrange_queued: bool,
    /// Thanh tiêu đề và viền của cửa sổ tự do (Desktop 3).
    pub decor: Decorations,
    divider_line: SolidColorBuffer,

    /// Hình con trỏ app đang yêu cầu (backend phần cứng tự vẽ con trỏ theo đây).
    pub cursor_status: CursorImageStatus,
    /// Backend phần cứng, khi chạy thẳng trên màn hình thật.
    pub udev: Option<crate::udev::UdevData>,
    /// Cho app gửi ảnh nằm sẵn trên GPU (chỉ có khi chạy trên phần cứng).
    pub dmabuf: Option<(DmabufState, DmabufGlobal)>,
    /// App xin đưa cửa sổ ra trước (xem activation.rs).
    pub xdg_activation_state: XdgActivationState,
    /// Lần gần nhất người dùng bấm vào thanh bar (biểu tượng ở khay…).
    pub bar_clicked_at: Option<std::time::Instant>,
    /// Số liệu khung hình, số lần app vẽ (stats.rs; `linux-distro --stats`).
    pub stats: crate::stats::FrameStats,
}

impl Comp {
    pub fn new(
        event_loop: &mut EventLoop<'static, LoopData>,
        display: Display<Self>,
        mod_key: Mod,
        config: Config,
        lock_command: Option<LockCommand>,
    ) -> Self {
        let dh = display.handle();
        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);

        // Gõ tiếng Việt: bộ gõ (fcitx5) nói chuyện qua input-method, app nhận chữ qua text-input.
        // fcitx5 chỉ dùng input-method khi có cả virtual-keyboard (để trả lại các phím nó không
        // xử lý); thiếu nó thì fcitx5 bỏ qua, app Wayland (Slack, Chromium…) không gõ được tiếng Việt.
        TextInputManagerState::new::<Self>(&dh);
        InputMethodManagerState::new::<Self, _>(&dh, |_client| true);
        VirtualKeyboardManagerState::new::<Self, _>(&dh, |_client| true);
        // xwayland-satellite và nhiều app cần viewporter để co giãn ảnh; app vẽ sắc nét ở tỉ lệ lẻ
        // (1,25; 1,5…) nhờ fractional-scale cùng viewporter.
        ViewporterState::new::<Self>(&dh);
        FractionalScaleManagerState::new::<Self>(&dh);
        // Khoá màn hình (chương trình khoá nào hỗ trợ ext-session-lock cũng dùng được), và cho app
        // xin giữ màn hình không tự khoá khi đang xem video.
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&dh, |_client| true);
        IdleInhibitManagerState::new::<Self>(&dh);
        // App xin đưa cửa sổ ra trước (bấm biểu tượng ở khay, mở lại app đang chạy…): activation.rs.
        let xdg_activation_state = XdgActivationState::new::<Self>(&dh);

        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        // Bàn phím và chuột luôn có. Compositor thật trên phần cứng sẽ theo dõi thiết bị cắm/rút.
        seat.add_keyboard(Default::default(), REPEAT_DELAY_MS as i32, REPEAT_RATE as i32).expect("tạo bàn phím");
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
            xdg_decoration_state,
            layer_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            session_lock_state,
            popups: PopupManager::default(),
            seat,
            config,
            auto_scale: HashMap::new(),
            lock: Lock::new(lock_command),
            desks: Desks::new(),
            mod_key,
            ipc: Ipc::default(),
            drag: None,
            hover_divider: None,
            cursor: CursorShape::Default,
            last_divider_click: None,
            swallow_release: false,
            media_repeat: None,
            super_alone: false,
            launcher_request: false,
            grab_cursor: None,
            resizing: None,
            snap_preview: None,
            arrange_queued: false,
            decor: Decorations::default(),
            divider_line: SolidColorBuffer::new((3, 3), ACCENT),
            cursor_status: CursorImageStatus::default_named(),
            udev: None,
            dmabuf: None,
            xdg_activation_state,
            bar_clicked_at: None,
            stats: crate::stats::FrameStats::default(),
        }
    }

    /// Giữ con trỏ trong phạm vi các màn hình (khi chuột di chuyển tương đối, trên phần cứng).
    pub fn clamp_to_outputs(&self, pos: Point<f64, Logical>) -> Point<f64, Logical> {
        let geos: Vec<Rectangle32> = self.space.outputs().filter_map(|o| self.space.output_geometry(o)).collect();
        if geos.is_empty() {
            return pos;
        }
        let max_x = geos.iter().map(|g| g.loc.x + g.size.w).max().unwrap_or(0) as f64;
        let x = pos.x.clamp(0.0, (max_x - 1.0).max(0.0));
        let max_y = geos
            .iter()
            .find(|g| (g.loc.x as f64..(g.loc.x + g.size.w) as f64).contains(&x))
            .map_or(geos[0].size.h, |g| g.loc.y + g.size.h) as f64;
        (x, pos.y.clamp(0.0, (max_y - 1.0).max(0.0))).into()
    }

    /// Khe dưới con trỏ, chỉ có ở Desktop 2. Vùng bắt rộng hơn khe 2 px mỗi bên cho dễ trúng.
    pub fn divider_at(&self, pos: Point<f64, Logical>) -> Option<DividerRef> {
        if self.desks.desk != Desk::Two {
            return None;
        }
        let (px, py) = (pos.x as f32, pos.y as f32);
        let lay = self.desks.tree.layout(tile_area(self.usable_rect(), self.desks.tree.params.gap as i32));
        lay.dividers
            .iter()
            .find(|d| {
                let (gx, gy) = match d.dir {
                    Dir::Row => (2.0, 0.0),
                    Dir::Col => (0.0, 2.0),
                };
                px >= d.rect.x - gx && px < d.rect.x + d.rect.w + gx && py >= d.rect.y - gy && py < d.rect.y + d.rect.h + gy
            })
            .map(|d| DividerRef { split: d.split, index: d.index, dir: d.dir })
    }

    /// Hình con trỏ theo khe đang kéo hoặc đang rê chuột.
    pub fn update_cursor(&mut self) {
        if let Some(shape) = self.grab_cursor {
            self.cursor = shape;
            return;
        }
        if let Some((_, DecoHit::Edge(edges))) = self.decor.hover {
            self.cursor = edges.cursor();
            return;
        }
        self.cursor = match self.drag.or(self.hover_divider).map(|d| d.dir) {
            Some(Dir::Row) => CursorShape::ResizeH,
            Some(Dir::Col) => CursorShape::ResizeV,
            None => CursorShape::Default,
        };
    }

    /// Vạch xanh trên khe đang kéo hoặc đang rê chuột, vẽ đè lên màn hình.
    pub fn overlay_elements(&mut self) -> Vec<SolidColorRenderElement> {
        let Some(active) = self.drag.or(self.hover_divider) else { return Vec::new() };
        if self.desks.desk != Desk::Two {
            return Vec::new();
        }
        let out = self.output_rect();
        let lay = self.desks.tree.layout(tile_area(self.usable_rect(), self.desks.tree.params.gap as i32));
        let Some(d) = lay.dividers.iter().find(|d| d.split == active.split && d.index == active.index) else {
            return Vec::new();
        };
        let (x, y, w, h) = match d.dir {
            Dir::Row => (d.rect.x + d.rect.w / 2.0 - 1.5, d.rect.y + LINE_INSET, 3.0, d.rect.h - 2.0 * LINE_INSET),
            Dir::Col => (d.rect.x + LINE_INSET, d.rect.y + d.rect.h / 2.0 - 1.5, d.rect.w - 2.0 * LINE_INSET, 3.0),
        };
        if w < 1.0 || h < 1.0 {
            return Vec::new();
        }
        self.divider_line.update((w.round() as i32, h.round() as i32), ACCENT);
        // Toạ độ trong màn hình, đổi ra pixel thật theo tỉ lệ của màn hình desktop.
        let scale = self.main_output().map_or(1.0, |o| o.current_scale().fractional_scale());
        let loc = Point::<f64, Logical>::from(((x - out.loc.x as f32) as f64, (y - out.loc.y as f32) as f64))
            .to_physical_precise_round(scale);
        vec![SolidColorRenderElement::from_buffer(&self.divider_line, loc, scale, 1.0, Kind::Unspecified)]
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
                // App vẽ khung mới, mở/đóng cửa sổ, đổi tiêu đề, đổi con trỏ…: vẽ lại.
                data.state.queue_redraw();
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

    /// Có bề mặt layer-shell lớp Overlay/Top (thanh bar) dưới điểm `pos`.
    pub fn top_layer_under(&self, pos: Point<f64, Logical>) -> bool {
        let Some(output) = self.space.outputs().next() else { return false };
        let local = pos - self.output_rect().loc.to_f64();
        let layers = layer_map_for_output(output);
        let hide_bar = self.bar_hidden();
        layers.layer_under(Layer::Overlay, local).is_some()
            || layers.layer_under(Layer::Top, local).is_some_and(|l| !crate::render::hidden_layer(l, hide_bar))
    }

    /// Thanh bar đang bị cửa sổ toàn màn hình che (không vẽ, không nhận chuột).
    pub fn bar_hidden(&self) -> bool {
        self.desks.shown_fullscreen().is_some()
    }

    /// Bề mặt dưới con trỏ: lớp Overlay/Top (thanh bar) trước, rồi cửa sổ, rồi lớp Bottom/Background.
    /// Đang khoá thì chỉ có bề mặt của chương trình khoá.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.lock.active() {
            return self.lock_surface_under(pos);
        }
        let output = self.space.outputs().next()?;
        let out_loc = self.output_rect().loc;
        let layers = layer_map_for_output(output);
        let local = pos - out_loc.to_f64();
        let hide_bar = self.bar_hidden();
        let in_layer = |layer_kind| {
            let layer = layers.layer_under(layer_kind, local).filter(|l| !crate::render::hidden_layer(l, hide_bar))?;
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
        if self.lock.active() {
            return None;
        }
        let (window, _) = self.space.element_under(pos)?;
        self.desks.id_of_window(window)
    }

    /// Đặt mọi cửa sổ theo mô hình hai desktop: hiện cửa sổ cần hiện ở đúng chỗ, báo kích thước
    /// cho app, ẩn phần còn lại, chuyển bàn phím sang cửa sổ đang chọn, rồi báo cho thanh bar.
    pub fn arrange(&mut self) {
        self.queue_redraw();
        // Khe giữa các ô theo cỡ màn hình (hoặc cấu hình): đặt trước khi tính bố cục.
        self.desks.tree.params.gap = crate::config::gap_for(self.output_rect().size.w, self.config.gaps) as f32;
        let usable = self.usable_rect();
        let visible = self.desks.visible(usable, self.output_rect());
        let shown: HashSet<WinId> = visible.iter().map(|(id, _)| *id).collect();
        let hidden: Vec<Window> =
            self.desks.windows().filter(|(id, _)| !shown.contains(id)).map(|(_, w)| w.clone()).collect();
        for w in hidden {
            self.space.unmap_elem(&w);
        }

        let focused = self.desks.focused();
        // Bấm chọn cửa sổ, chuyển tab, đổi desktop…: cửa sổ đang chọn thành cửa sổ dùng gần nhất.
        self.desks.note_focus();
        // Đặt theo thứ tự trả về (Desktop 3: dưới cùng trước), mỗi lần đặt là đưa lên trên cùng.
        for (id, rect) in visible {
            let Some(w) = self.desks.window(id).cloned() else { continue };
            w.set_activated(Some(id) == focused);
            // Cửa sổ tự do có thanh tiêu đề của compositor: `rect` là cả khung, app chỉ nhận phần dưới.
            let top = self.deco_top(id);
            let rect = Rectangle::new((rect.loc.x, rect.loc.y + top).into(), (rect.size.w, (rect.size.h - top).max(1)).into());
            let floating = self.desks.is_floating(id);
            let snap = if floating { self.desks.float_of(id).and_then(|f| f.snap(id)) } else { None };
            let fullscreen = self.desks.is_fullscreen(id);
            let maximized = !fullscreen && snap == Some(layout::Snap::Maximized);
            // Cửa sổ tự do xếp nửa / một phần tư màn hình cũng sát cạnh như ô ở Desktop 2.
            let tiled = !fullscreen && (!floating || (snap.is_some() && !maximized));
            let resizing = self.resizing == Some(id);
            if let Some(tl) = w.toplevel() {
                tl.with_pending_state(|s| {
                    s.size = Some(rect.size);
                    // Báo cho app biết nó đang được xếp sát cạnh: bỏ bóng đổ, bỏ bo góc. Cửa sổ tự do
                    // thì không (app GTK vẽ lại bóng đổ, bo góc như bình thường).
                    for st in [
                        xdg_toplevel::State::TiledLeft,
                        xdg_toplevel::State::TiledRight,
                        xdg_toplevel::State::TiledTop,
                        xdg_toplevel::State::TiledBottom,
                    ] {
                        if tiled {
                            s.states.set(st);
                        } else {
                            s.states.unset(st);
                        }
                    }
                    for (st, on) in [
                        (xdg_toplevel::State::Maximized, maximized),
                        (xdg_toplevel::State::Resizing, resizing),
                        (xdg_toplevel::State::Fullscreen, fullscreen),
                    ] {
                        if on {
                            s.states.set(st);
                        } else {
                            s.states.unset(st);
                        }
                    }
                });
                // Lần configure đầu được gửi khi app commit lần đầu (xem handlers.rs).
                if tl.is_initial_configure_sent() {
                    tl.send_pending_configure();
                }
            }
            // Vị trí trong Space là góc phần cửa sổ thật (không tính bóng đổ app tự vẽ).
            self.space.map_element(w, rect.loc, false);
        }

        self.update_keyboard_focus();
        self.refresh_scales();
        self.broadcast();
    }

    /// Bề mặt layer-shell lớp Overlay/Top đang xin giữ bàn phím độc quyền (ví dụ trung tâm điều
    /// khiển của thanh bar khi mở).
    fn exclusive_layer(&self) -> Option<WlSurface> {
        self.space.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            map.layers()
                .filter(|l| matches!(l.layer(), Layer::Overlay | Layer::Top))
                .filter(|l| !crate::render::hidden_layer(l, self.bar_hidden()))
                .find(|l| l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive)
                .map(|l| l.wl_surface().clone())
        })
    }

    /// Chuyển bàn phím cho đúng chỗ: chương trình khoá (đang khoá), bề mặt layer-shell xin giữ bàn
    /// phím, rồi mới tới cửa sổ đang chọn.
    pub fn update_keyboard_focus(&mut self) {
        let keyboard = self.seat.get_keyboard().expect("bàn phím");
        let target = if self.lock.active() {
            self.lock_focus()
        } else if let Some(layer) = self.exclusive_layer() {
            Some(layer)
        } else if grabbed_except_ime(&keyboard) {
            // Menu (popup) đang giữ bàn phím thì để yên, nếu không menu sẽ mất phím và tự đóng.
            // Bộ gõ giữ bàn phím suốt lúc ô nhập liệu bật: vẫn đổi focus như thường.
            return;
        } else {
            self.desks
                .focused()
                .and_then(|id| self.desks.window(id))
                .and_then(|w| w.toplevel())
                .map(|t| t.wl_surface().clone())
        };
        if keyboard.current_focus() != target {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Đặt lại vị trí một cửa sổ sau khi app commit (viền của app có thể đổi theo kích thước mới).
    pub fn reposition(&mut self, id: WinId) {
        // Cửa sổ tự do đang toàn màn hình: đặt theo màn hình, không theo chỗ của nó ở Desktop 3.
        if self.desks.float_of(id).is_some() && !self.desks.is_fullscreen(id) {
            self.floating_committed(id);
            return;
        }
        let (Some(w), Some(rect)) = (self.desks.window(id).cloned(), self.desks.target(id)) else { return };
        if self.space.element_location(&w).is_some_and(|loc| loc != rect.loc) {
            self.space.map_element(w, rect.loc, false);
        }
    }
}

impl Comp {
    /// Hẹn xếp lại cửa sổ ở cuối vòng sự kiện này. Dùng trong lúc kéo chuột: khi đó Smithay đang
    /// giữ khoá của chuột, mà `arrange` có thể hỏi vị trí chuột (đang khoá màn hình) và sẽ treo.
    /// Nhiều lần hẹn trong một vòng chỉ xếp một lần.
    pub fn arrange_soon(&mut self) {
        if self.arrange_queued {
            return;
        }
        self.arrange_queued = true;
        self.loop_handle.insert_idle(|data| {
            data.state.arrange_queued = false;
            data.state.arrange();
        });
    }

    /// Cửa sổ tự do (Desktop 3 hoặc lớp nổi) vừa vẽ: cập nhật cỡ thật (lần đầu thì đặt vào chỗ
    /// trống; hộp thoại thì vào giữa cửa sổ cha). Vị trí đổi thì xếp lại cả desktop, vì đặt riêng
    /// một cửa sổ sẽ đưa nó lên trên cùng, sai thứ tự chồng.
    fn floating_committed(&mut self, id: WinId) {
        let Some(w) = self.desks.window(id).cloned() else { return };
        let size = w.geometry().size;
        // Mô hình tính theo khung: cộng thêm thanh tiêu đề của compositor (nếu có).
        let top = self.deco_top(id);
        let (fw, fh) = (size.w, if size.h > 0 { size.h + top } else { 0 });
        let area = float_area(self.usable_rect());
        // Desktop 3 đang ẩn: chỉ ghi lần vẽ đầu (để biết cỡ app chọn). Các lần khác có thể là cỡ cũ
        // từ desktop trước, chưa theo cỡ mới (app chưa nhận configure khi đang ẩn).
        if !self.desks.is_floating(id) {
            if self.desks.floating.geo(id).is_none() {
                self.desks.floating.committed(id, fw, fh, area);
            }
            return;
        }
        let parent = self.parent_frame(&w);
        let Some(f) = self.desks.float_of_mut(id) else { return };
        let first = f.geo(id).is_none();
        let mut changed = f.committed(id, fw, fh, area);
        if let (true, Some(p), Some(g)) = (first, parent, f.geo(id)) {
            // Hộp thoại mở lần đầu: vào giữa cửa sổ cha (vẫn giữ trong màn hình).
            f.move_to(id, p.loc.x + (p.size.w - g.w) / 2, p.loc.y + (p.size.h - g.h) / 2, area);
            changed = true;
        }
        let mapped = self.space.element_location(&w);
        let wanted = self.desks.float_of(id).and_then(|f| f.geo(id)).map(|g| Point::from((g.x, g.y + top)));
        if changed || (mapped.is_some() && mapped != wanted) {
            self.arrange();
        }
    }

    /// Khung đang hiện của cửa sổ cha (hộp thoại), nếu cửa sổ cha đang hiện.
    fn parent_frame(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let parent = window.toplevel()?.parent()?;
        let pid = self.desks.id_of(&parent)?;
        let pw = self.desks.window(pid)?;
        let loc = self.space.element_location(pw)?;
        let size = pw.geometry().size;
        let top = self.deco_top(pid);
        Some(Rectangle::new((loc.x, loc.y - top).into(), (size.w, size.h + top).into()))
    }
}

/// Bàn phím đang bị giữ bởi thứ khác bộ gõ (menu của app…). Bộ gõ (fcitx5) giữ bàn phím suốt lúc
/// một ô nhập liệu đang bật, việc đó không được chặn đổi focus hay mở menu.
pub fn grabbed_except_ime(keyboard: &KeyboardHandle<Comp>) -> bool {
    keyboard.is_grabbed() && !keyboard.with_grab(|_, g| g.is::<InputMethodKeyboardGrab>()).unwrap_or(false)
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
