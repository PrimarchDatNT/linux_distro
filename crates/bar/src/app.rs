#![cfg(target_os = "linux")]
//! Client layer-shell: thanh bar neo trên cùng màn hình (giữ riêng 34 px), và trung tâm điều khiển
//! mở ra từ bar. Vẽ bằng bộ nhớ dùng chung (wl_shm). Vòng lặp calloop nhận: sự kiện Wayland, tin
//! IPC từ compositor, trạng thái máy từ luồng chạy lệnh (backend.rs), khay ứng dụng chạy nền từ
//! luồng D-Bus (tray.rs), đồng hồ.
//!
//! - Trung tâm điều khiển là một bề mặt layer-shell lớp Overlay ở góc phải trên, giữ bàn phím khi
//!   mở (gõ mật khẩu Wi-Fi, Esc để lùi/đóng). Kèm một bề mặt trong suốt phủ cả màn hình bên dưới nó:
//!   bấm ra ngoài bảng là đóng.
//! - Màn hình tỉ lệ cao: compositor báo tỉ lệ lẻ qua wp_fractional_scale, vẽ ảnh đúng số pixel thật
//!   rồi dùng viewport đặt cỡ logic. Không có hai giao thức đó thì dùng tỉ lệ nguyên.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};

use crate::backend::{self, Backend};
use crate::draw::{self, Fonts, Frame, HEIGHT, Hit, Region};
use crate::panel::{self, PRegion, Page, PanelHit, Power};
use crate::system::{Action, System};
use crate::tray::{self, Tray};
use crate::traymodel::{axis_amount, MenuItem, ScrollAcc, TrayAction, TrayItem, TrayUpdate};

/// Nút chuột trái, phải, giữa (BTN_LEFT… trong linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// Bảng điều khiển cách mép dưới thanh bar và mép phải màn hình chừng này pixel.
const PANEL_GAP: i32 = 6;
const PANEL_RIGHT: i32 = 8;

/// Trung tâm điều khiển đang mở.
struct PanelView {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    configured: bool,
    /// Chiều cao đang xin compositor (pixel logic).
    height: u32,
    regions: Vec<PRegion>,
    /// Bề mặt trong suốt phủ màn hình: bấm vào là đóng bảng.
    catcher: LayerSurface,
    catcher_viewport: Option<WpViewport>,
    /// Thanh trượt đang kéo.
    slider: Option<PRegion>,
}

struct Bar {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    viewporter: Option<WpViewporter>,
    /// Có cả hai thì vẽ được ở tỉ lệ lẻ.
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    loop_handle: LoopHandle<'static, Bar>,

    configured: bool,
    width: u32,
    scale: f32,
    exit: bool,

    fonts: Fonts,
    state: ipc::State,
    clock: String,
    hover: Option<Hit>,
    regions: Vec<Region>,
    /// Đầu ghi của socket IPC, để gửi lệnh cho compositor.
    ipc: Option<UnixStream>,

    system: System,
    backend: Backend,
    panel: Option<PanelView>,
    ui: panel::Ui,
    /// Mật khẩu Wi-Fi đang gõ (chỉ số ký tự đi vào phần vẽ).
    password: String,

    tray: Tray,
    tray_items: Vec<TrayItem>,
    /// Menu của app đang xem trong bảng (khoá app, các mục).
    tray_menu: Option<(String, Vec<MenuItem>)>,
    tray_scroll: ScrollAcc,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Bar> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let surface = compositor.create_surface(&qh);
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ScaleData).ok();
    let fractional_manager = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ScaleData).ok();
    let (viewport, fractional) = match (&viewporter, &fractional_manager) {
        (Some(vp), Some(fm)) => (
            Some(vp.get_viewport(&surface, &qh, ScaleData)),
            Some(fm.get_fractional_scale(&surface, &qh, ScaleData)),
        ),
        _ => (None, None),
    };
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Top, Some("bar"), None);
    layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, HEIGHT);
    layer.set_exclusive_zone(HEIGHT as i32);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    // Commit đầu tiên chưa có ảnh; compositor trả lời bằng configure cho biết bề rộng.
    layer.commit();

    let fonts = Fonts::load().ok_or("không tìm thấy font nào để vẽ")?;
    let pool = SlotPool::new((1920 * HEIGHT * 4) as usize, &shm)?;
    let (ipc, channel) = connect_ipc();
    let (backend, system_channel) = backend::spawn();
    let (tray, tray_channel) = tray::spawn();

    let mut bar = Bar {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        pool,
        layer,
        pointer: None,
        keyboard: None,
        viewporter,
        viewport,
        fractional,
        loop_handle: event_loop.handle(),
        configured: false,
        width: 0,
        scale: 1.0,
        exit: false,
        fonts,
        state: ipc::State { desk: 2, ..Default::default() },
        clock: crate::clock(),
        hover: None,
        regions: Vec::new(),
        ipc,
        system: System::default(),
        backend,
        panel: None,
        ui: panel::Ui::default(),
        password: String::new(),
        tray,
        tray_items: Vec::new(),
        tray_menu: None,
        tray_scroll: ScrollAcc::default(),
    };

    if let Some(channel) = channel {
        event_loop
            .handle()
            .insert_source(channel, |event, _, bar| {
                if let channel::Event::Msg(state) = event {
                    bar.state = state;
                    bar.draw();
                }
            })
            .map_err(|e| e.error)?;
    }
    event_loop
        .handle()
        .insert_source(system_channel, |event, _, bar| {
            if let channel::Event::Msg(system) = event {
                bar.system_changed(system);
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(tray_channel, |event, _, bar| {
            if let channel::Event::Msg(update) = event {
                bar.tray_changed(update);
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, bar| {
            let now = crate::clock();
            if now != bar.clock {
                bar.clock = now;
                bar.draw();
                bar.draw_panel();
            }
            TimeoutAction::ToDuration(Duration::from_secs(5))
        })
        .map_err(|e| e.error)?;

    while !bar.exit {
        event_loop.dispatch(None, &mut bar)?;
    }
    Ok(())
}

/// Kết nối tới compositor. Một luồng riêng đọc từng dòng trạng thái và chuyển vào vòng lặp chính.
fn connect_ipc() -> (Option<UnixStream>, Option<Channel<ipc::State>>) {
    let path = std::env::var_os(ipc::ENV).map(std::path::PathBuf::from).or_else(|| {
        std::env::var("WAYLAND_DISPLAY").ok().map(|d| ipc::socket_path(&d))
    });
    let Some(path) = path else {
        eprintln!("Không biết socket của compositor ({} chưa đặt): bar chạy không có danh sách cửa sổ.", ipc::ENV);
        return (None, None);
    };
    let stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Không kết nối được {}: {e}. Bar chạy không có danh sách cửa sổ.", path.display());
            return (None, None);
        }
    };
    let Ok(reader) = stream.try_clone() else { return (Some(stream), None) };
    let (tx, rx) = channel::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Some(state) = ipc::decode::<ipc::State>(&line) {
                if tx.send(state).is_err() {
                    break;
                }
            }
        }
    });
    (Some(stream), Some(rx))
}

/// Xoá trắng mật khẩu đang gõ.
fn wipe(s: &mut String) {
    // An toàn: ghi 0 vào các byte hiện có, chuỗi vẫn là UTF-8 hợp lệ trước khi bị cắt về rỗng.
    for b in unsafe { s.as_bytes_mut() } {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    s.clear();
}

impl Bar {
    fn draw(&mut self) {
        if !self.configured || self.width == 0 {
            return;
        }
        let frame = Frame {
            state: &self.state,
            clock: &self.clock,
            hover: self.hover,
            system: &self.system,
            panel_open: self.panel.is_some(),
            tray: &self.tray_items,
        };
        let (canvas, regions) = draw::draw(&mut self.fonts, &frame, self.width, self.scale);
        self.regions = regions;
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Ok((buffer, data)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888) else {
            eprintln!("Không cấp được bộ nhớ cho ảnh {w}×{h}");
            return;
        };
        // Xrgb8888 little-endian: B, G, R, X.
        for (dst, src) in data.chunks_exact_mut(4).zip(canvas.pixels.chunks_exact(3)) {
            dst.copy_from_slice(&[src[2], src[1], src[0], 0xff]);
        }
        let surface = self.layer.wl_surface();
        match &self.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(self.width as i32, HEIGHT as i32);
            }
            None => surface.set_buffer_scale(self.scale as i32),
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            self.layer.commit();
        }
    }

    /// Vẽ lại trung tâm điều khiển (nếu đang mở). Nội dung đổi chiều cao thì xin compositor cỡ mới.
    fn draw_panel(&mut self) {
        let scale = if self.viewport.is_some() { self.scale } else { self.scale.round().max(1.0) };
        let Some(view) = self.panel.as_mut() else { return };
        if !view.configured {
            return;
        }
        let today = chrono::Local::now().date_naive();
        let menu = self
            .tray_menu
            .as_ref()
            .filter(|(key, _)| self.ui.tray_key.as_ref() == Some(key))
            .map(|(_, items)| items.as_slice());
        let drawn = panel::draw(&mut self.fonts, &self.system, &self.tray_items, menu, &self.ui, today, scale);
        view.regions = drawn.regions;
        let height = drawn.height as u32;
        if height != view.height {
            view.height = height;
            view.layer.set_size(panel::WIDTH as u32, height);
        }
        let argb = panel::to_argb_rounded(&drawn.canvas, scale);
        let (w, h) = (drawn.canvas.width as i32, drawn.canvas.height as i32);
        let Ok((buffer, data)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else { return };
        // SlotPool làm tròn vùng nhớ lên bội số 64 byte: chỉ chép đúng phần của ảnh.
        data[..argb.len()].copy_from_slice(&argb);
        let surface = view.layer.wl_surface();
        match &view.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(panel::WIDTH as i32, height as i32);
            }
            None => surface.set_buffer_scale(scale as i32),
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }

    fn open_panel(&mut self, qh: &QueueHandle<Self>) {
        if self.panel.is_some() {
            return;
        }
        let catcher_surface = self.compositor.create_surface(qh);
        let catcher_viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&catcher_surface, qh, ScaleData));
        let catcher = self.layer_shell.create_layer_surface(qh, catcher_surface, Layer::Top, Some("bar-catcher"), None);
        catcher.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        catcher.set_exclusive_zone(-1);
        catcher.set_keyboard_interactivity(KeyboardInteractivity::None);
        catcher.commit();

        let surface = self.compositor.create_surface(qh);
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, qh, ScaleData));
        let layer = self.layer_shell.create_layer_surface(qh, surface, Layer::Overlay, Some("bar-panel"), None);
        layer.set_anchor(Anchor::TOP | Anchor::RIGHT);
        layer.set_margin(PANEL_GAP, PANEL_RIGHT, 0, 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        // Chiều cao đúng biết sau lần vẽ đầu; xin tạm, vẽ xong sẽ xin lại.
        layer.set_size(panel::WIDTH as u32, 400);
        layer.commit();

        self.ui = panel::Ui::default();
        self.panel = Some(PanelView {
            layer,
            viewport,
            configured: false,
            height: 400,
            regions: Vec::new(),
            catcher,
            catcher_viewport,
            slider: None,
        });
        self.draw();
    }

    fn close_panel(&mut self) {
        if let Some(view) = self.panel.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
            if let Some(vp) = view.catcher_viewport {
                vp.destroy();
            }
        }
        wipe(&mut self.password);
        self.ui = panel::Ui::default();
        self.draw();
    }

    fn tray_changed(&mut self, update: TrayUpdate) {
        match update {
            TrayUpdate::Items(items) => {
                // App đang xem menu vừa thoát: về trang chính.
                if let Some(key) = &self.ui.tray_key {
                    if !items.iter().any(|t| t.key == *key) {
                        self.ui.page = Page::Main;
                        self.ui.tray_key = None;
                        self.tray_menu = None;
                    }
                }
                self.tray_items = items;
            }
            TrayUpdate::Menu { key, items } => self.tray_menu = Some((key, items)),
        }
        self.draw();
        self.draw_panel();
    }

    /// Mở bảng điều khiển ở trang menu của app `key`.
    fn open_tray_menu(&mut self, key: String, qh: &QueueHandle<Self>) {
        self.open_panel(qh);
        self.ui.page = Page::Tray;
        self.ui.tray_key = Some(key.clone());
        self.ui.menu_path.clear();
        self.tray_menu = None;
        self.tray.send(TrayAction::OpenMenu { key });
        self.draw_panel();
    }

    /// Bấm biểu tượng app trên thanh bar: trái để mở app (hoặc menu, nếu app chỉ có menu), phải để
    /// mở menu trong bảng điều khiển, giữa để làm việc phụ của app.
    fn tray_click(&mut self, i: usize, button: u32, x: f32, qh: &QueueHandle<Self>) {
        let Some(item) = self.tray_items.get(i).cloned() else { return };
        let (x, y) = (x.round() as i32, 0);
        match button {
            BTN_LEFT if !item.item_is_menu => self.tray.send(TrayAction::Activate { key: item.key, x, y }),
            BTN_LEFT | BTN_RIGHT if item.has_menu => {
                if self.panel.is_some() && self.ui.tray_key.as_ref() == Some(&item.key) {
                    self.close_panel();
                } else {
                    self.open_tray_menu(item.key, qh);
                }
            }
            BTN_RIGHT | BTN_MIDDLE => self.tray.send(TrayAction::Secondary { key: item.key, x, y }),
            _ => {}
        }
    }

    fn system_changed(&mut self, system: System) {
        // Mạng đang nhập mật khẩu vừa kết nối được: thôi hiện ô nhập.
        if let Some((ssid, _)) = &self.ui.password {
            if system.wifi.as_ref().and_then(|w| w.active()).is_some_and(|n| n.ssid == *ssid) {
                self.ui.password = None;
                wipe(&mut self.password);
            }
        }
        self.system = system;
        self.draw();
        self.draw_panel();
    }

    fn send(&mut self, cmd: ipc::Command) {
        if let Some(stream) = &mut self.ipc {
            if stream.write_all(ipc::encode(&cmd).as_bytes()).is_err() {
                eprintln!("Mất kết nối với compositor.");
                self.ipc = None;
            }
        }
    }

    fn click(&mut self, hit: Hit, qh: &QueueHandle<Self>) {
        let cmd = match hit {
            Hit::Desk(d) => ipc::Command::Desk { desk: d },
            Hit::Tab(id) => ipc::Command::Activate { id },
            Hit::Close(id) => ipc::Command::Close { id },
            Hit::Terminal => ipc::Command::Terminal,
            Hit::Lock => ipc::Command::Lock,
            Hit::Tray(_) => return,
            Hit::Controls => {
                if self.panel.is_some() {
                    self.close_panel();
                } else {
                    self.open_panel(qh);
                }
                return;
            }
        };
        self.send(cmd);
    }

    /// Đặt giá trị thanh trượt theo vị trí con trỏ; cập nhật ngay trên màn hình, gửi việc cho backend.
    fn slide(&mut self, region: PRegion, x: f32) {
        let v = panel::slider_value(&region, x);
        match region.hit {
            PanelHit::Volume => {
                if let Some(a) = self.system.audio.as_mut() {
                    a.volume = v;
                }
                self.backend.send(Action::SetVolume(v));
            }
            PanelHit::Brightness => {
                self.system.brightness = Some(v.max(0.02));
                self.backend.send(Action::SetBrightness(v));
            }
            _ => {}
        }
        self.draw_panel();
    }

    fn panel_click(&mut self, hit: PanelHit, x: f32) {
        let sys = &self.system;
        match hit {
            PanelHit::WifiToggle => {
                let on = sys.wifi.as_ref().is_some_and(|w| w.enabled);
                self.backend.send(Action::SetWifi(!on));
            }
            PanelHit::WifiOpen => {
                self.ui.page = Page::Wifi;
                self.backend.send(Action::ScanWifi);
            }
            PanelHit::BtToggle => {
                let on = sys.bluetooth.as_ref().is_some_and(|b| b.powered);
                self.backend.send(Action::SetBluetooth(!on));
            }
            PanelHit::BtOpen => self.ui.page = Page::Bluetooth,
            PanelHit::Mute => self.backend.send(Action::ToggleMute),
            PanelHit::Volume | PanelHit::Brightness => {
                let region = self.panel.as_ref().and_then(|v| v.regions.iter().find(|r| r.hit == hit).copied());
                if let (Some(view), Some(region)) = (self.panel.as_mut(), region) {
                    view.slider = Some(region);
                    self.slide(region, x);
                }
            }
            PanelHit::MonthPrev => self.ui.month -= 1,
            PanelHit::MonthNext => self.ui.month += 1,
            PanelHit::MonthToday => self.ui.month = 0,
            PanelHit::Power(p) => self.power(p),
            PanelHit::Back => self.back(),
            PanelHit::TrayItem(i) => {
                let Some(item) = self.tray_items.get(i).cloned() else { return };
                if item.has_menu {
                    self.ui.page = Page::Tray;
                    self.ui.tray_key = Some(item.key.clone());
                    self.ui.menu_path.clear();
                    self.tray_menu = None;
                    self.tray.send(TrayAction::OpenMenu { key: item.key });
                } else {
                    self.tray.send(TrayAction::Activate { key: item.key, x: 0, y: 0 });
                    self.close_panel();
                    return;
                }
            }
            PanelHit::MenuItem(id) => {
                let Some(key) = self.ui.tray_key.clone() else { return };
                let has_children = self.tray_menu.as_ref().is_some_and(|(_, items)| {
                    panel::submenu(items, &self.ui.menu_path).iter().any(|m| m.id == id && !m.children.is_empty())
                });
                if has_children {
                    self.ui.menu_path.push(id);
                } else {
                    // Bấm một mục: app tự làm việc của nó (mở cửa sổ, thoát…), đóng bảng như menu.
                    self.tray.send(TrayAction::MenuEvent { key, id });
                    self.close_panel();
                    return;
                }
            }
            PanelHit::Switch => match self.ui.page {
                Page::Wifi => {
                    let on = sys.wifi.as_ref().is_some_and(|w| w.enabled);
                    self.backend.send(Action::SetWifi(!on));
                }
                Page::Bluetooth => {
                    let on = sys.bluetooth.as_ref().is_some_and(|b| b.powered);
                    self.backend.send(Action::SetBluetooth(!on));
                }
                Page::Main | Page::Tray => {}
            },
            PanelHit::Scan => match self.ui.page {
                Page::Wifi => self.backend.send(Action::ScanWifi),
                Page::Bluetooth => self.backend.send(Action::ScanBluetooth),
                Page::Main | Page::Tray => {}
            },
            PanelHit::Network(i) => {
                let Some(net) = sys.wifi.as_ref().and_then(|w| w.networks.get(i)).cloned() else { return };
                if net.active {
                    self.backend.send(Action::DisconnectWifi);
                } else if net.secure && !net.saved {
                    wipe(&mut self.password);
                    self.ui.password = Some((net.ssid, 0));
                } else {
                    self.backend.send(Action::ConnectWifi { ssid: net.ssid, password: None });
                }
            }
            PanelHit::PasswordConnect => self.submit_password(),
            PanelHit::PasswordCancel => {
                self.ui.password = None;
                wipe(&mut self.password);
            }
            PanelHit::Device(i) => {
                let Some(d) = sys.bluetooth.as_ref().and_then(|b| b.devices.get(i)).cloned() else { return };
                let action = match (d.paired, d.connected) {
                    (_, true) => Action::DisconnectBt(d.mac),
                    (true, false) => Action::ConnectBt(d.mac),
                    (false, false) => Action::PairBt(d.mac),
                };
                self.backend.send(action);
            }
        }
        self.draw_panel();
    }

    /// Lùi một bước: thoát ô mật khẩu, menu con, trang con.
    fn back(&mut self) {
        if self.ui.password.is_some() {
            self.ui.password = None;
            wipe(&mut self.password);
        } else if self.ui.page == Page::Tray && self.ui.menu_path.pop().is_some() {
            // đã lùi ra menu cha
        } else {
            self.ui.page = Page::Main;
            self.ui.tray_key = None;
            self.tray_menu = None;
        }
    }

    fn submit_password(&mut self) {
        let Some((ssid, _)) = self.ui.password.take() else { return };
        let password = std::mem::take(&mut self.password);
        self.backend.send(Action::ConnectWifi { ssid, password: Some(password) });
    }

    /// Nút nguồn. Đăng xuất, khởi động lại, tắt máy phải bấm hai lần (lần đầu nút đỏ lên 4 giây).
    fn power(&mut self, p: Power) {
        if p.needs_confirm() && self.ui.confirm != Some(p) {
            self.ui.confirm = Some(p);
            let timer = Timer::from_duration(Duration::from_secs(4));
            let _ = self.loop_handle.insert_source(timer, move |_, _, bar| {
                if bar.ui.confirm == Some(p) {
                    bar.ui.confirm = None;
                    bar.draw_panel();
                }
                TimeoutAction::Drop
            });
            return;
        }
        self.ui.confirm = None;
        match p {
            Power::Lock => self.send(ipc::Command::Lock),
            Power::Logout => self.send(ipc::Command::Quit),
            Power::Suspend => self.backend.send(Action::Suspend),
            Power::Reboot => self.backend.send(Action::Reboot),
            Power::PowerOff => self.backend.send(Action::PowerOff),
        }
        self.close_panel();
    }

    fn panel_key(&mut self, event: &KeyEvent) {
        if self.panel.is_none() {
            return;
        }
        let k = event.keysym;
        if k == Keysym::Escape {
            if self.ui.page == Page::Main && self.ui.password.is_none() {
                self.close_panel();
                return;
            }
            self.back();
        } else if self.ui.password.is_some() {
            if k == Keysym::Return || k == Keysym::KP_Enter {
                self.submit_password();
            } else if k == Keysym::BackSpace {
                self.password.pop();
            } else if let Some(text) = event.utf8.as_deref().filter(|t| !t.chars().any(char::is_control)) {
                self.password.push_str(text);
            } else {
                return;
            }
            let n = self.password.chars().count();
            if let Some((_, count)) = self.ui.password.as_mut() {
                *count = n;
            }
        } else {
            return;
        }
        self.draw_panel();
    }
}

impl CompositorHandler for Bar {
    /// Tỉ lệ nguyên, chỉ dùng khi compositor không có fractional-scale.
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        let factor = factor.max(1) as f32;
        if self.fractional.is_none() && factor != self.scale {
            self.scale = factor;
            self.draw();
            self.draw_panel();
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Bar {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Bar {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if layer == &self.layer {
            self.exit = true;
        } else {
            self.close_panel();
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if layer == &self.layer {
            self.width = if configure.new_size.0 > 0 { configure.new_size.0 } else { 1280 };
            self.configured = true;
            self.draw();
            return;
        }
        let Some(view) = self.panel.as_mut() else { return };
        if layer == &view.layer {
            view.configured = true;
            self.draw_panel();
        } else if layer == &view.catcher {
            // Bề mặt trong suốt: một điểm ảnh trong suốt, giãn ra cả màn hình.
            let (w, h) = (configure.new_size.0.max(1) as i32, configure.new_size.1.max(1) as i32);
            let (bw, bh) = if view.catcher_viewport.is_some() { (1, 1) } else { (w, h) };
            if let Ok((buffer, data)) = self.pool.create_buffer(bw, bh, bw * 4, wl_shm::Format::Argb8888) {
                data.fill(0);
                let surface = view.catcher.wl_surface();
                if let Some(vp) = &view.catcher_viewport {
                    vp.set_destination(w, h);
                }
                surface.damage_buffer(0, 0, bw, bh);
                if buffer.attach_to(surface).is_ok() {
                    view.catcher.commit();
                }
            }
        }
    }
}

impl SeatHandler for Bar {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(|bar: &mut Bar, _: &wl_keyboard::WlKeyboard, event: KeyEvent| bar.panel_key(&event));
            self.keyboard = self.seat_state.get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(), repeat).ok();
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Bar {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.panel_key(&event);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.panel_key(&event);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

impl PointerHandler for Bar {
    fn pointer_frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            let (x, y) = (event.position.0 as f32, event.position.1 as f32);
            if &event.surface == self.layer.wl_surface() {
                match event.kind {
                    PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                        let hover = draw::hit_test(&self.regions, x);
                        if hover != self.hover {
                            self.hover = hover;
                            self.draw();
                        }
                    }
                    PointerEventKind::Leave { .. } => {
                        if self.hover.take().is_some() {
                            self.draw();
                        }
                    }
                    PointerEventKind::Press { button, .. } => match draw::hit_test(&self.regions, x) {
                        Some(Hit::Tray(i)) => self.tray_click(i, button, x, qh),
                        Some(hit) if button == BTN_LEFT => self.click(hit, qh),
                        _ => {}
                    },
                    PointerEventKind::Axis { vertical, horizontal, .. } => {
                        // Cuộn chuột trên biểu tượng app: chuyển cho app (ví dụ đổi âm lượng).
                        if let Some(Hit::Tray(i)) = draw::hit_test(&self.regions, x) {
                            if let Some(item) = self.tray_items.get(i) {
                                let amount = [vertical, horizontal].map(|a| axis_amount(a.value120, a.discrete, a.absolute));
                                for (delta, horizontal) in self.tray_scroll.add(&item.key, amount) {
                                    self.tray.send(TrayAction::Scroll { key: item.key.clone(), delta, horizontal });
                                }
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let Some(view) = self.panel.as_mut() else { continue };
            if &event.surface == view.catcher.wl_surface() {
                // Bấm ra ngoài bảng: đóng.
                if matches!(event.kind, PointerEventKind::Press { .. }) {
                    self.close_panel();
                    return;
                }
                continue;
            }
            if &event.surface != view.layer.wl_surface() {
                continue;
            }
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    if let Some(region) = view.slider {
                        self.slide(region, x);
                        continue;
                    }
                    let hover = panel::hit_test(&view.regions, x, y);
                    if hover != self.ui.hover {
                        self.ui.hover = hover;
                        self.draw_panel();
                    }
                }
                PointerEventKind::Leave { .. } => {
                    view.slider = None;
                    if self.ui.hover.take().is_some() {
                        self.draw_panel();
                    }
                }
                PointerEventKind::Press { button: BTN_LEFT, .. } => {
                    if let Some(hit) = panel::hit_test(&view.regions, x, y) {
                        self.panel_click(hit, x);
                    }
                }
                PointerEventKind::Release { button: BTN_LEFT, .. } => view.slider = None,
                _ => {}
            }
        }
    }
}

impl ShmHandler for Bar {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Dữ liệu cho các đối tượng viewporter / fractional-scale (sctk không có sẵn).
struct ScaleData;

impl Dispatch2<WpViewporter, Bar> for ScaleData {
    fn event(&self, _: &mut Bar, _: &WpViewporter, _: <WpViewporter as Proxy>::Event, _: &Connection, _: &QueueHandle<Bar>) {}
}

impl Dispatch2<WpViewport, Bar> for ScaleData {
    fn event(&self, _: &mut Bar, _: &WpViewport, _: <WpViewport as Proxy>::Event, _: &Connection, _: &QueueHandle<Bar>) {}
}

impl Dispatch2<WpFractionalScaleManagerV1, Bar> for ScaleData {
    fn event(
        &self,
        _: &mut Bar,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Bar>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, Bar> for ScaleData {
    /// Compositor báo tỉ lệ, đơn vị 1/120.
    fn event(&self, bar: &mut Bar, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &Connection, _: &QueueHandle<Bar>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let scale = scale as f32 / 120.0;
            if scale != bar.scale {
                bar.scale = scale;
                bar.draw();
                bar.draw_panel();
            }
        }
    }
}

delegate_registry!(Bar);

impl ProvidesRegistryState for Bar {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Bar);
