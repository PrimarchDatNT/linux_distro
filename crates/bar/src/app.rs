#![cfg(target_os = "linux")]
//! Client layer-shell: thanh bar neo trên cùng màn hình (giữ riêng 34 px), và trung tâm điều khiển
//! mở ra từ bar. Vẽ bằng bộ nhớ dùng chung (wl_shm). Vòng lặp calloop nhận: sự kiện Wayland, tin
//! IPC từ compositor, trạng thái máy từ luồng chạy lệnh (backend.rs), khay ứng dụng chạy nền từ
//! luồng D-Bus (tray.rs), đồng hồ.
//!
//! - Trung tâm điều khiển là một bề mặt layer-shell lớp Overlay ở góc phải trên, giữ bàn phím khi
//!   mở (gõ mật khẩu Wi-Fi, Esc để lùi/đóng). Kèm một bề mặt trong suốt phủ cả màn hình bên dưới nó:
//!   bấm ra ngoài bảng là đóng.
//! - Phím âm lượng / độ sáng: compositor chuyển phím qua IPC; bar đổi mức ngay trên giao diện, gửi
//!   việc cho backend và hiện bảng mức (OSD): bề mặt lớp Overlay ở giữa phía dưới, không nhận chuột,
//!   tự ẩn sau một lúc.
//! - Phím phát nhạc: gửi việc cho luồng MPRIS (mpris.rs), bảng mức hiện tên bài; bài đổi trong lúc
//!   bảng còn hiện (bấm bài tiếp) thì bảng cập nhật theo.
//! - Menu ứng dụng (nút `+`, hoặc phím Super bấm một mình — compositor báo qua IPC): bề mặt lớp
//!   Overlay giữ bàn phím, kèm bề mặt trong suốt phủ màn hình để bấm ra ngoài là đóng. App được
//!   compositor chạy (lệnh IPC `Launch`), để nó là con của compositor như mọi app khác.
//! - Màn hình tỉ lệ cao: compositor báo tỉ lệ lẻ qua wp_fractional_scale, vẽ ảnh đúng số pixel thật
//!   rồi dùng viewport đặt cỡ logic. Không có hai giao thức đó thì dùng tỉ lệ nguyên.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region as WlRegionObj};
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
use crate::desktop::{self, App};
use crate::draw::{self, Fonts, Frame, HEIGHT, Hit, Region};
use crate::icons::IconFinder;
use crate::launcher::{self, Launcher};
use crate::mpris::{self, Mpris};
use crate::mprismodel::{Command as PlayerCommand, Playback, Player};
use crate::osd::{self, Osd};
use crate::panel::{self, PRegion, Page, PanelHit, Power};
use crate::system::{Action, System};
use crate::tray::{self, Tray};
use crate::traymodel::{axis_amount, Icon, MenuItem, ScrollAcc, TrayAction, TrayItem, TrayUpdate};

/// Nút chuột trái, phải, giữa (BTN_LEFT… trong linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// Bảng điều khiển cách mép dưới thanh bar và mép phải màn hình chừng này pixel.
const PANEL_GAP: i32 = 6;
const PANEL_RIGHT: i32 = 8;

/// Bảng mức hiện bao lâu sau lần bấm phím cuối (như KDE).
const OSD_TIMEOUT: Duration = Duration::from_millis(1800);
/// Sau lần bấm phím cuối chừng này, mới tin lại mức đọc từ máy (đọc giữa chừng có thể là mức cũ).
const MEDIA_HOLD: Duration = Duration::from_millis(1000);
/// Phím tua tới/lui bao nhiêu (như KDE: 5 giây).
const SEEK_US: i64 = 5_000_000;

/// Tin từ compositor.
enum FromCompositor {
    State(ipc::State),
    Key(ipc::KeyPress),
    Toggle(ipc::Toggle),
}

/// Menu ứng dụng đang mở.
struct LauncherView {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    configured: bool,
    /// Bề mặt trong suốt phủ màn hình: bấm vào là đóng menu.
    catcher: LayerSurface,
    catcher_viewport: Option<WpViewport>,
}

/// Bảng mức (OSD) đang hiện.
struct OsdView {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    configured: bool,
    shown: Osd,
    /// Ẩn lúc này.
    until: Instant,
}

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
    qh: QueueHandle<Bar>,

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

    osd: Option<OsdView>,
    /// Đang có hẹn giờ ẩn bảng mức.
    osd_timer: bool,
    /// Vừa bấm phím âm lượng / độ sáng: tới lúc này vẫn giữ mức đã đặt, không lấy mức đọc từ máy.
    media_hold: Option<Instant>,

    mpris: Mpris,
    /// Trình phát nhạc đang chọn (luồng MPRIS báo về).
    player: Option<Player>,
    /// Vừa bấm phím phát nhạc này: tới lúc đó, trình phát đổi gì thì bảng mức cập nhật theo.
    player_follow: Option<(Instant, ipc::MediaKey)>,

    launcher: Option<LauncherView>,
    menu: Launcher,
    /// Các app (đọc lại mỗi lần mở menu) và số lần mở từng app.
    apps: Vec<App>,
    app_counts: HashMap<String, u32>,
    /// Biểu tượng app đã đọc theo tên (`None`: không tìm thấy), và bộ tìm biểu tượng trong theme.
    app_icons: HashMap<String, Option<Icon>>,
    icon_finder: Option<IconFinder>,
    /// Phần lẻ của lần cuộn bàn di chuột trên menu.
    menu_scroll: f64,
    /// Tên app theo mã, cho tab cửa sổ (đọc lúc bar mở và mỗi lần mở menu ứng dụng).
    app_names: HashMap<String, String>,
    /// Tên biểu tượng (`Icon=` trong file .desktop) theo mã app, cho tab cửa sổ.
    app_icon_names: HashMap<String, String>,
    /// Biểu tượng app trên tab, theo app_id; đọc ở cỡ `tab_icon_px`, đổi tỉ lệ thì đọc lại.
    tab_icons: HashMap<String, Option<Icon>>,
    tab_icon_px: u32,
    /// Tìm biểu tượng app: hình chính app cài trước, rồi Papirus (`IconFinder::for_apps`).
    tab_icon_finder: Option<IconFinder>,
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
    let devices_channel = crate::devices::spawn();
    let (mpris, mpris_channel) = mpris::spawn();

    let all_apps = desktop::load_all();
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
        qh: qh.clone(),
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
        osd: None,
        osd_timer: false,
        media_hold: None,
        mpris,
        player: None,
        player_follow: None,
        launcher: None,
        menu: Launcher::default(),
        apps: Vec::new(),
        app_counts: HashMap::new(),
        app_icons: HashMap::new(),
        icon_finder: None,
        menu_scroll: 0.0,
        app_names: desktop::name_map(&all_apps),
        app_icon_names: desktop::icon_map(&all_apps),
        tab_icons: HashMap::new(),
        tab_icon_px: 0,
        tab_icon_finder: None,
    };

    if let Some(channel) = channel {
        event_loop
            .handle()
            .insert_source(channel, |event, _, bar| match event {
                channel::Event::Msg(FromCompositor::State(state)) => {
                    bar.state = state;
                    bar.draw();
                }
                channel::Event::Msg(FromCompositor::Key(press)) => bar.media_key(press),
                channel::Event::Msg(FromCompositor::Toggle(t)) => match t.toggle {
                    ipc::BarSurface::Launcher => bar.toggle_launcher(),
                },
                channel::Event::Closed => {}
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
    // Bấm thông báo thiết bị vừa cắm: compositor mở Dolphin (kèm mã kích hoạt, cửa sổ ra trước).
    event_loop
        .handle()
        .insert_source(devices_channel, |event, _, bar| {
            if let channel::Event::Msg(launch) = event {
                bar.run_command(launch.command, crate::devices::dolphin_ids());
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(mpris_channel, |event, _, bar| {
            if let channel::Event::Msg(player) = event {
                bar.player_changed(player);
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

/// Đoán trước trạng thái phát/dừng sau việc `cmd`, để giao diện đổi ngay (trình phát báo lại
/// trạng thái thật ngay sau đó).
fn predict(p: &mut Player, cmd: PlayerCommand) {
    if let Some((method, _)) = crate::mprismodel::method_for(cmd, p) {
        p.status = match method {
            "Play" => Playback::Playing,
            "Pause" => Playback::Paused,
            "Stop" => Playback::Stopped,
            _ => p.status,
        };
    }
}

/// Vẽ bề mặt trong suốt (bấm ra ngoài bảng/menu là đóng): một điểm ảnh trong suốt giãn ra cả màn
/// hình nếu có viewport, không thì ảnh trong suốt đúng cỡ.
fn fill_transparent(pool: &mut SlotPool, layer: &LayerSurface, viewport: Option<&WpViewport>, size: (u32, u32)) {
    let (w, h) = (size.0.max(1) as i32, size.1.max(1) as i32);
    let (bw, bh) = if viewport.is_some() { (1, 1) } else { (w, h) };
    if let Ok((buffer, data)) = pool.create_buffer(bw, bh, bw * 4, wl_shm::Format::Argb8888) {
        data.fill(0);
        let surface = layer.wl_surface();
        if let Some(vp) = viewport {
            vp.set_destination(w, h);
        }
        surface.damage_buffer(0, 0, bw, bh);
        if buffer.attach_to(surface).is_ok() {
            layer.commit();
        }
    }
}

/// Bảng mức cho phím phát nhạc `key`: phát/dừng thì biểu tượng theo trạng thái của trình phát, phím
/// khác thì biểu tượng của việc vừa làm; tên bài, rồi "ca sĩ · app".
fn player_osd(key: ipc::MediaKey, p: &Player) -> Osd {
    use ipc::MediaKey;
    let icon = match key {
        MediaKey::Next => osd::I_NEXT,
        MediaKey::Previous => osd::I_PREV,
        MediaKey::SeekForward => osd::I_FORWARD,
        MediaKey::SeekBackward => osd::I_BACKWARD,
        _ => match p.status {
            Playback::Playing => osd::I_PLAY,
            Playback::Paused => osd::I_PAUSE,
            Playback::Stopped => osd::I_STOP,
        },
    };
    let name = p.display_name();
    if p.title.is_empty() {
        return Osd::Media { icon, title: name, subtitle: p.artist.clone() };
    }
    let subtitle = [p.artist.as_str(), name.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    Osd::Media { icon, title: p.title.clone(), subtitle }
}

/// Kết nối tới compositor. Một luồng riêng đọc từng dòng trạng thái và chuyển vào vòng lặp chính.
fn connect_ipc() -> (Option<UnixStream>, Option<Channel<FromCompositor>>) {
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
            let msg = if let Some(press) = ipc::decode::<ipc::KeyPress>(&line) {
                FromCompositor::Key(press)
            } else if let Some(t) = ipc::decode::<ipc::Toggle>(&line) {
                FromCompositor::Toggle(t)
            } else if let Some(state) = ipc::decode::<ipc::State>(&line) {
                FromCompositor::State(state)
            } else {
                continue;
            };
            if tx.send(msg).is_err() {
                break;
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
    /// Đọc biểu tượng cho các app chưa có trên tab (mỗi app_id một lần, ở cỡ đúng tỉ lệ màn hình).
    fn load_tab_icons(&mut self) {
        let px = (draw::TAB_ICON * self.scale).round() as u32;
        if px != self.tab_icon_px {
            self.tab_icons.clear();
            self.tab_icon_px = px;
        }
        let finder = self.tab_icon_finder.get_or_insert_with(IconFinder::for_apps);
        for win in &self.state.windows {
            if !self.tab_icons.contains_key(&win.app_id) {
                let icon = finder.load_app_icon(&win.app_id, &self.app_icon_names, px);
                self.tab_icons.insert(win.app_id.clone(), icon);
            }
        }
    }

    fn draw(&mut self) {
        if !self.configured || self.width == 0 {
            return;
        }
        self.load_tab_icons();
        let frame = Frame {
            state: &self.state,
            clock: &self.clock,
            hover: self.hover,
            system: &self.system,
            panel_open: self.panel.is_some(),
            tray: &self.tray_items,
            names: &self.app_names,
            tab_icons: &self.tab_icons,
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
        let drawn = panel::draw(&mut self.fonts, &self.system, &self.tray_items, menu, self.player.as_ref(), &self.ui, today, scale);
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
        self.close_launcher();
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
            // Vừa bấm biểu tượng của app: compositor đưa cửa sổ của nó ra trước (kể cả ở desktop khác).
            TrayUpdate::Activated { pid } => self.send(ipc::Command::FocusPid { pid }),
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

    /// Phím phát nhạc: gửi việc cho trình phát đang chọn, hiện bảng mức với trạng thái đoán trước
    /// (trình phát báo lại trạng thái thật ngay sau đó).
    fn player_key(&mut self, key: ipc::MediaKey) {
        use ipc::MediaKey;
        let Some(p) = self.player.as_mut() else {
            self.show_osd(Osd::no_player());
            return;
        };
        let cmd = match key {
            MediaKey::PlayPause => PlayerCommand::PlayPause,
            MediaKey::Pause => PlayerCommand::Pause,
            MediaKey::Stop => PlayerCommand::Stop,
            MediaKey::Next => PlayerCommand::Next,
            MediaKey::Previous => PlayerCommand::Previous,
            MediaKey::SeekForward => PlayerCommand::Seek(SEEK_US),
            MediaKey::SeekBackward => PlayerCommand::Seek(-SEEK_US),
            _ => return,
        };
        predict(p, cmd);
        let shown = player_osd(key, p);
        self.mpris.send(cmd);
        self.player_follow = Some((Instant::now() + OSD_TIMEOUT, key));
        self.show_osd(shown);
        self.draw_panel();
    }

    /// Luồng MPRIS báo trình phát đang chọn (hoặc thông tin của nó) đổi.
    fn player_changed(&mut self, player: Option<Player>) {
        self.player = player;
        self.draw_panel();
        let Some((until, key)) = self.player_follow else { return };
        if Instant::now() > until || !self.osd.as_ref().is_some_and(|v| matches!(v.shown, Osd::Media { .. })) {
            self.player_follow = None;
            return;
        }
        let shown = match &self.player {
            Some(p) => player_osd(key, p),
            None => Osd::no_player(),
        };
        self.show_osd(shown);
    }

    /// Phím âm lượng / độ sáng (compositor chuyển qua IPC): đổi mức ngay trên giao diện, gửi việc
    /// cho backend, hiện bảng mức.
    fn media_key(&mut self, press: ipc::KeyPress) {
        use ipc::MediaKey;
        if matches!(
            press.key,
            MediaKey::PlayPause
                | MediaKey::Pause
                | MediaKey::Stop
                | MediaKey::Next
                | MediaKey::Previous
                | MediaKey::SeekForward
                | MediaKey::SeekBackward
        ) {
            self.player_key(press.key);
            return;
        }
        let sys = &mut self.system;
        let shown = match press.key {
            MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute => match sys.audio.as_mut() {
                None => Osd::no_audio(),
                Some(a) => {
                    if press.key == MediaKey::Mute {
                        a.muted = !a.muted;
                        self.backend.send(Action::SetMute(a.muted));
                    } else {
                        let v = osd::next_volume(a.volume, press.key == MediaKey::VolumeUp, press.fine);
                        if (v - a.volume).abs() > 1e-4 {
                            a.volume = v;
                            self.backend.send(Action::SetVolume(v));
                        }
                        // Như KDE: chỉnh âm lượng thì còn tiếng là bật tiếng, về 0% là tắt tiếng.
                        let muted = v <= 0.0;
                        if muted != a.muted {
                            a.muted = muted;
                            self.backend.send(Action::SetMute(muted));
                        }
                    }
                    Osd::Volume { level: a.volume, muted: a.muted }
                }
            },
            MediaKey::MicMute => match sys.mic_muted {
                None => Osd::no_mic(),
                Some(m) => {
                    sys.mic_muted = Some(!m);
                    self.backend.send(Action::SetMicMute(!m));
                    Osd::Mic { muted: !m }
                }
            },
            MediaKey::PlayPause
            | MediaKey::Pause
            | MediaKey::Stop
            | MediaKey::Next
            | MediaKey::Previous
            | MediaKey::SeekForward
            | MediaKey::SeekBackward => return,
            MediaKey::BrightnessUp | MediaKey::BrightnessDown => match sys.brightness {
                None => Osd::no_backlight(),
                Some(b) => {
                    let v = osd::next_brightness(b, sys.backlight_max, press.key == MediaKey::BrightnessUp, press.fine);
                    if (v - b).abs() > 1e-4 {
                        sys.brightness = Some(v);
                        self.backend.send(Action::SetBrightness(v));
                    }
                    Osd::Brightness { level: v }
                }
            },
        };
        self.media_hold = Some(Instant::now() + MEDIA_HOLD);
        self.show_osd(shown);
        self.draw();
        self.draw_panel();
    }

    fn toggle_launcher(&mut self) {
        if self.launcher.is_some() {
            self.close_launcher();
        } else {
            self.open_launcher();
        }
    }

    /// Mở menu ứng dụng: đọc lại danh sách app (app vừa cài cũng có), đóng trung tâm điều khiển.
    fn open_launcher(&mut self) {
        if self.launcher.is_some() {
            return;
        }
        self.close_panel();
        self.apps = desktop::load_all();
        self.app_names = desktop::name_map(&self.apps);
        self.app_counts = desktop::load_counts();
        self.menu = Launcher::default();
        self.menu.refresh(&self.apps, &self.app_counts);
        let qh = self.qh.clone();
        let catcher_surface = self.compositor.create_surface(&qh);
        let catcher_viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&catcher_surface, &qh, ScaleData));
        let catcher = self.layer_shell.create_layer_surface(&qh, catcher_surface, Layer::Top, Some("bar-launcher-catcher"), None);
        catcher.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        catcher.set_exclusive_zone(-1);
        catcher.set_keyboard_interactivity(KeyboardInteractivity::None);
        catcher.commit();
        let surface = self.compositor.create_surface(&qh);
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, ScaleData));
        let layer = self.layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("bar-launcher"), None);
        layer.set_anchor(Anchor::TOP);
        layer.set_margin(self.launcher_margin(), 0, 0, 0);
        layer.set_size(launcher::WIDTH as u32, launcher::HEIGHT as u32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.commit();
        self.launcher = Some(LauncherView { layer, viewport, configured: false, catcher, catcher_viewport });
    }

    /// Khoảng cách từ mép trên màn hình tới menu: ở khoảng một phần sáu chiều cao (như KRunner,
    /// Spotlight: ô tìm kiếm ngang tầm mắt, danh sách thả xuống dưới).
    fn launcher_margin(&self) -> i32 {
        let height = self.output_state.outputs().next().and_then(|o| self.output_state.info(&o)).and_then(|i| i.logical_size);
        match height {
            Some((_, h)) if h > 0 => (h / 6).max(HEIGHT as i32 + 8).min((h - launcher::HEIGHT as i32).max(0)),
            _ => 120,
        }
    }

    fn close_launcher(&mut self) {
        if let Some(view) = self.launcher.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
            if let Some(vp) = view.catcher_viewport {
                vp.destroy();
            }
        }
    }

    fn draw_launcher(&mut self) {
        let scale = if self.viewport.is_some() { self.scale } else { self.scale.round().max(1.0) };
        let Some(view) = self.launcher.as_ref() else { return };
        if !view.configured {
            return;
        }
        // Biểu tượng của các dòng đang thấy: lần đầu phải duyệt theme, sau đó nhớ lại.
        let want = (launcher::ICON * scale).round() as u32;
        let finder = self.icon_finder.get_or_insert_with(IconFinder::new);
        for i in self.menu.visible() {
            let app = &self.apps[self.menu.results[i]];
            if !self.app_icons.contains_key(&app.icon) {
                let icon = if app.icon.is_empty() { None } else { finder.load(&app.icon, None, want) };
                self.app_icons.insert(app.icon.clone(), icon);
            }
        }
        let canvas = launcher::draw(&mut self.fonts, &self.apps, &self.menu, &self.app_icons, scale);
        let argb = panel::to_argb_rounded_r(&canvas, scale, launcher::RADIUS);
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Ok((buffer, data)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else { return };
        data[..argb.len()].copy_from_slice(&argb);
        let surface = view.layer.wl_surface();
        match &view.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(launcher::WIDTH as i32, launcher::HEIGHT as i32);
            }
            None => surface.set_buffer_scale(scale as i32),
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }

    /// Chạy một lệnh (qua `sh -c`): nhờ compositor chạy, không có compositor thì tự chạy.
    fn run_command(&mut self, command: String, app_ids: Vec<String>) {
        if self.ipc.is_some() {
            self.send(ipc::Command::Launch { command, terminal: false, app_ids });
        } else if let Err(e) = std::process::Command::new("sh").args(["-c", &command]).spawn() {
            eprintln!("Không chạy được {command}: {e}");
        }
    }

    /// Mở app ở vị trí `pos` của danh sách đang hiện: compositor chạy nó, menu đóng lại.
    fn launch(&mut self, pos: usize) {
        let Some(&i) = self.menu.results.get(pos) else { return };
        let app = &self.apps[i];
        *self.app_counts.entry(app.id.clone()).or_insert(0) += 1;
        desktop::save_counts(&self.app_counts);
        let (command, terminal) = (desktop::command(&app.exec), app.terminal);
        let app_ids = desktop::app_ids(app);
        self.close_launcher();
        if self.ipc.is_some() {
            self.send(ipc::Command::Launch { command, terminal, app_ids });
        } else if let Err(e) = std::process::Command::new("sh").args(["-c", &command]).spawn() {
            eprintln!("Không chạy được {command}: {e}");
        }
    }

    /// Phím khi menu ứng dụng đang mở: gõ để tìm, mũi tên chọn, Enter mở, Esc đóng.
    fn launcher_key(&mut self, event: &KeyEvent) {
        let k = event.keysym;
        if k == Keysym::Escape {
            self.close_launcher();
            return;
        } else if k == Keysym::Return || k == Keysym::KP_Enter {
            let pos = self.menu.selected;
            self.launch(pos);
            return;
        } else if k == Keysym::Up {
            self.menu.move_by(-1);
        } else if k == Keysym::Down || k == Keysym::Tab {
            self.menu.move_by(1);
        } else if k == Keysym::Page_Up {
            self.menu.move_by(-(launcher::ROWS as i32));
        } else if k == Keysym::Page_Down {
            self.menu.move_by(launcher::ROWS as i32);
        } else if k == Keysym::BackSpace {
            if self.menu.query.pop().is_none() {
                return;
            }
            self.menu.refresh(&self.apps, &self.app_counts);
        } else if let Some(text) = event.utf8.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
            self.menu.query.push_str(text);
            self.menu.refresh(&self.apps, &self.app_counts);
        } else {
            return;
        }
        self.draw_launcher();
    }

    /// Hiện (hoặc cập nhật) bảng mức, hẹn giờ ẩn.
    fn show_osd(&mut self, shown: Osd) {
        let until = Instant::now() + OSD_TIMEOUT;
        match self.osd.as_mut() {
            Some(view) => {
                view.shown = shown;
                view.until = until;
                self.draw_osd();
            }
            None => {
                let qh = self.qh.clone();
                let surface = self.compositor.create_surface(&qh);
                let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, ScaleData));
                // Không nhận chuột: bấm xuyên qua bảng xuống cửa sổ bên dưới.
                if let Ok(region) = WlRegionObj::new(&self.compositor) {
                    surface.set_input_region(Some(region.wl_region()));
                }
                let layer = self.layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("bar-osd"), None);
                layer.set_anchor(Anchor::BOTTOM);
                layer.set_margin(0, 0, self.osd_margin(), 0);
                layer.set_size(osd::WIDTH as u32, osd::HEIGHT as u32);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.commit();
                self.osd = Some(OsdView { layer, viewport, configured: false, shown, until });
            }
        }
        if !self.osd_timer {
            self.osd_timer = true;
            let inserted = self.loop_handle.insert_source(Timer::from_deadline(until), |_, _, bar| {
                let Some(until) = bar.osd.as_ref().map(|v| v.until) else {
                    bar.osd_timer = false;
                    return TimeoutAction::Drop;
                };
                if Instant::now() < until {
                    return TimeoutAction::ToInstant(until);
                }
                bar.close_osd();
                bar.osd_timer = false;
                TimeoutAction::Drop
            });
            if inserted.is_err() {
                self.osd_timer = false;
            }
        }
    }

    /// Khoảng cách từ mép dưới màn hình tới bảng mức: tâm bảng ở 2/3 chiều cao màn hình (như KDE).
    fn osd_margin(&self) -> i32 {
        let height = self.output_state.outputs().next().and_then(|o| self.output_state.info(&o)).and_then(|i| i.logical_size);
        match height {
            Some((_, h)) if h > 0 => (h / 3 - osd::HEIGHT as i32 / 2).max(0),
            _ => osd::MARGIN_BOTTOM,
        }
    }

    fn close_osd(&mut self) {
        if let Some(view) = self.osd.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
        }
    }

    fn draw_osd(&mut self) {
        let scale = if self.viewport.is_some() { self.scale } else { self.scale.round().max(1.0) };
        let Some(view) = self.osd.as_ref() else { return };
        if !view.configured {
            return;
        }
        let canvas = osd::draw(&mut self.fonts, &view.shown, scale);
        let argb = panel::to_argb_rounded_r(&canvas, scale, osd::RADIUS);
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Ok((buffer, data)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else { return };
        data[..argb.len()].copy_from_slice(&argb);
        let surface = view.layer.wl_surface();
        match &view.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(osd::WIDTH as i32, osd::HEIGHT as i32);
            }
            None => surface.set_buffer_scale(scale as i32),
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }

    fn system_changed(&mut self, mut system: System) {
        // Vừa bấm phím âm lượng / độ sáng: mức đọc được lúc này có thể là mức trước khi đổi.
        if self.media_hold.is_some_and(|t| Instant::now() < t) {
            system.audio = self.system.audio.clone();
            system.mic_muted = self.system.mic_muted;
            system.brightness = self.system.brightness;
            system.backlight_max = self.system.backlight_max;
        }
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
            Hit::Apps => {
                self.toggle_launcher();
                return;
            }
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
            PanelHit::MediaPrev | PanelHit::MediaPlayPause | PanelHit::MediaNext => {
                let cmd = match hit {
                    PanelHit::MediaPrev => PlayerCommand::Previous,
                    PanelHit::MediaNext => PlayerCommand::Next,
                    _ => PlayerCommand::PlayPause,
                };
                if let Some(p) = self.player.as_mut() {
                    predict(p, cmd);
                    self.mpris.send(cmd);
                }
            }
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
            self.draw_osd();
            self.draw_launcher();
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
        } else if self.osd.as_ref().is_some_and(|v| &v.layer == layer) {
            self.close_osd();
        } else if self.launcher.as_ref().is_some_and(|v| &v.layer == layer || &v.catcher == layer) {
            self.close_launcher();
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
        if let Some(view) = self.osd.as_mut().filter(|v| &v.layer == layer) {
            view.configured = true;
            self.draw_osd();
            return;
        }
        if let Some(view) = self.launcher.as_mut().filter(|v| &v.layer == layer) {
            view.configured = true;
            self.draw_launcher();
            return;
        }
        if let Some(view) = self.launcher.as_ref().filter(|v| &v.catcher == layer) {
            fill_transparent(&mut self.pool, &view.catcher, view.catcher_viewport.as_ref(), configure.new_size);
            return;
        }
        let Some(view) = self.panel.as_mut() else { return };
        if layer == &view.layer {
            view.configured = true;
            self.draw_panel();
        } else if layer == &view.catcher {
            fill_transparent(&mut self.pool, &view.catcher, view.catcher_viewport.as_ref(), configure.new_size);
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
        if self.launcher.is_some() {
            self.launcher_key(&event);
            return;
        }
        self.panel_key(&event);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        if self.launcher.is_some() {
            self.launcher_key(&event);
            return;
        }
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
            if let Some(view) = self.launcher.as_ref() {
                if &event.surface == view.catcher.wl_surface() {
                    // Bấm ra ngoài menu: đóng.
                    if matches!(event.kind, PointerEventKind::Press { .. }) {
                        self.close_launcher();
                        return;
                    }
                    continue;
                }
                if &event.surface == view.layer.wl_surface() {
                    match event.kind {
                        PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                            let hover = self.menu.row_at(y);
                            if hover != self.menu.hover {
                                self.menu.hover = hover;
                                self.draw_launcher();
                            }
                        }
                        PointerEventKind::Leave { .. } => {
                            if self.menu.hover.take().is_some() {
                                self.draw_launcher();
                            }
                        }
                        PointerEventKind::Press { button: BTN_LEFT, .. } => {
                            if let Some(pos) = self.menu.row_at(y) {
                                self.launch(pos);
                                return;
                            }
                        }
                        PointerEventKind::Axis { vertical, .. } => {
                            // Một nấc bánh xe (hoặc khoảng 15 đơn vị bàn di chuột) là một dòng.
                            self.menu_scroll += axis_amount(vertical.value120, vertical.discrete, vertical.absolute) / 120.0;
                            let rows = self.menu_scroll.trunc();
                            if rows != 0.0 {
                                self.menu_scroll -= rows;
                                self.menu.scroll_by(rows as i32);
                                self.menu.hover = self.menu.row_at(y);
                                self.draw_launcher();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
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
                bar.draw_osd();
                bar.draw_launcher();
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
