#![cfg(target_os = "linux")]
//! Client layer-shell: thanh bar neo trên cùng màn hình (giữ riêng 34 px), và trung tâm điều khiển
//! mở ra từ bar. Vẽ bằng bộ nhớ dùng chung (wl_shm). Vòng lặp calloop nhận: sự kiện Wayland, tin
//! IPC từ compositor, trạng thái máy từ luồng chạy lệnh (`services::system`), khay ứng dụng chạy
//! nền từ luồng D-Bus (`services::tray`), đồng hồ.
//!
//! - Trung tâm điều khiển là một bề mặt layer-shell lớp Overlay ở góc phải trên, giữ bàn phím khi
//!   mở (gõ mật khẩu Wi-Fi, Esc để lùi/đóng). Kèm một bề mặt trong suốt phủ cả màn hình bên dưới nó:
//!   bấm ra ngoài bảng là đóng.
//! - Phím âm lượng / độ sáng: compositor chuyển phím qua IPC; bar đổi mức ngay trên giao diện, gửi
//!   việc cho backend và hiện bảng mức (OSD): bề mặt lớp Overlay ở giữa phía dưới, không nhận chuột,
//!   tự ẩn sau một lúc.
//! - Phím phát nhạc: gửi việc cho luồng MPRIS (`services::mpris`), bảng mức hiện tên bài; bài đổi trong lúc
//!   bảng còn hiện (bấm bài tiếp) thì bảng cập nhật theo.
//! - Menu ứng dụng (nút `+`, hoặc phím Super bấm một mình — compositor báo qua IPC): bề mặt lớp
//!   Overlay giữ bàn phím, kèm bề mặt trong suốt phủ màn hình để bấm ra ngoài là đóng. App được
//!   compositor chạy (lệnh IPC `Launch`), để nó là con của compositor như mọi app khác.
//! - Màn hình tỉ lệ cao: compositor báo tỉ lệ lẻ qua wp_fractional_scale, vẽ ảnh đúng số pixel thật
//!   rồi dùng viewport đặt cỡ logic. Không có hai giao thức đó thì dùng tỉ lệ nguyên.
//! - Lịch sử clipboard (`clipboard.rs`, như Klipper): trình quản lý clipboard qua ext-data-control;
//!   Super+V (compositor báo qua IPC) mở thẳng trang Clipboard của trung tâm điều khiển.

mod accent;
mod apps_menu;
mod clipboard;
mod controls;
mod display;
mod media;
mod surfaces;
mod wayland;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicI32;
use std::time::{Duration, Instant};

use smithay_client_toolkit::compositor::CompositorState;
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::calloop::channel;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_pointer};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::WpFractionalScaleV1,
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::Shm;

use ui_kit::wl::{NoEvents, OnScale};

use crate::link::{self, CompositorLink, FromCompositor};
use crate::services::system::{self, Backend};
use crate::model::apps::App;
use crate::services::apps as app_files;
use crate::ui::bar::{Fonts, HEIGHT, Hit, Region};
use crate::services::icons::IconFinder;
use crate::ui::launcher::Launcher;
use crate::services::mpris::{self, Mpris};
use crate::model::player::Player;
use crate::ui::osd::Osd;
use crate::ui::panel::{self, PRegion};
use crate::model::system::System;
use crate::services::tray::{self, Tray};
use crate::model::scroll::ScrollAcc;
use crate::model::startup::{Part, Startup};
use crate::model::tray::{MenuItem, TrayItem};
use ui_kit::Icon;

/// Bảng điều khiển cách mép dưới thanh bar và mép phải màn hình chừng này pixel.
const PANEL_GAP: i32 = 6;

/// Kết quả đọc đĩa ở luồng nền, gửi về vòng lặp chính.
enum Loaded {
    /// Danh sách app (`apps_loaded`).
    Apps(Vec<App>),
    /// Số lần mở từng app, đọc một lần lúc bar mở, trước danh sách app đầu tiên.
    Counts(HashMap<String, u32>),
    /// Biểu tượng menu luồng nền vừa tìm ra (tên → file ảnh, `None`: không có), theo thứ tự menu; đợt
    /// cuối kèm bộ tìm biểu tượng, cho app có sau này (`menu_icons_found`).
    MenuIcons(Vec<(String, Option<PathBuf>)>, Option<IconFinder>),
}
const PANEL_RIGHT: i32 = 8;

/// Bảng mức hiện bao lâu sau lần bấm phím cuối (như KDE).
const OSD_TIMEOUT: Duration = Duration::from_millis(1800);
/// Sau lần bấm phím cuối chừng này, mới tin lại mức đọc từ máy (đọc giữa chừng có thể là mức cũ).
const MEDIA_HOLD: Duration = Duration::from_millis(1000);
/// Phím tua tới/lui bao nhiêu (như KDE: 5 giây).
const SEEK_US: i64 = 5_000_000;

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
    /// Bề rộng, chiều cao đang xin compositor (pixel logic).
    width: u32,
    height: u32,
    regions: Vec<PRegion>,
    /// Bề mặt trong suốt phủ màn hình: bấm vào là đóng bảng.
    catcher: LayerSurface,
    catcher_viewport: Option<WpViewport>,
    /// Thanh trượt đang kéo.
    slider: Option<PRegion>,
    /// Lần vẽ gần nhất: vẽ lại riêng một thành phần thì sửa thẳng trên đó.
    frame: Option<PanelFrame>,
}

/// Ảnh đang hiện của trung tâm điều khiển: ảnh RGB, ảnh BGRA đã bo góc gửi compositor, chỗ các
/// thành phần vẽ lại riêng được, và tỉ lệ đã vẽ.
struct PanelFrame {
    canvas: textrender::Canvas,
    argb: Vec<u8>,
    components: Vec<panel::Slot>,
    scale: f32,
}

/// Phần nào của trung tâm điều khiển cần vẽ lại ở `flush_panel`, sau loạt sự kiện đang chờ (kéo
/// thanh trượt sinh ra nhiều sự kiện rê chuột mỗi khung, chỉ cần vẽ trạng thái cuối).
#[derive(Debug, Default, PartialEq)]
enum PanelDirty {
    #[default]
    Clean,
    /// Chỉ state của các thành phần này đổi (như recomposition): vẽ lại riêng chúng.
    Components(Vec<panel::Component>),
    Full,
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
    link: Box<dyn CompositorLink>,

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
    /// Phần của trung tâm điều khiển chờ vẽ lại.
    panel_dirty: PanelDirty,
    /// Vừa kéo thanh nhiệt độ Night Light: tới lúc này giữ mức đang kéo, không lấy mức compositor báo
    /// lại (là mức của lần đặt trước).
    night_hold: Option<Instant>,

    mpris: Mpris,
    /// Trình phát nhạc đang chọn (luồng MPRIS báo về).
    player: Option<Player>,
    /// Vừa bấm phím phát nhạc này: tới lúc đó, trình phát đổi gì thì bảng mức cập nhật theo.
    player_follow: Option<(Instant, ipc::MediaKey)>,

    launcher: Option<LauncherView>,
    menu: Launcher,
    /// Các app (đọc ở luồng nền lúc bar mở, đọc lại mỗi lần mở menu) và số lần mở từng app.
    apps: Vec<App>,
    app_counts: HashMap<String, u32>,
    /// Biểu tượng app đã đọc theo tên (`None`: không tìm thấy).
    app_icons: HashMap<String, Option<Icon>>,
    /// Luồng nền tìm trước biểu tượng menu (`warm_menu_icons`, một lần): đã bắt đầu chưa, mã luồng khi
    /// đang chạy (0: chưa chạy hoặc đã xong), file ảnh nó tìm ra theo tên, và bộ tìm nó gửi về lúc xong.
    menu_icons_warming: bool,
    menu_icons_tid: Arc<AtomicI32>,
    menu_icon_paths: HashMap<String, Option<PathBuf>>,
    icon_finder: Option<IconFinder>,
    /// Phần lẻ của lần cuộn bàn di chuột trên menu.
    menu_scroll: f64,
    /// Tên app theo mã, cho tab cửa sổ (đọc ở luồng nền lúc bar mở, và mỗi lần mở menu ứng dụng).
    app_names: HashMap<String, String>,
    /// Tên biểu tượng (`Icon=` trong file .desktop) theo mã app, cho tab cửa sổ.
    app_icon_names: HashMap<String, String>,
    /// Biểu tượng app trên tab, theo app_id; đọc ở cỡ `tab_icon_px`, đổi tỉ lệ thì đọc lại.
    tab_icons: HashMap<String, Option<Icon>>,
    tab_icon_px: u32,
    /// Tìm biểu tượng app: hình chính app cài trước, rồi Papirus (`IconFinder::for_apps`).
    tab_icon_finder: Option<IconFinder>,
    /// App_id mà tab chỉ có biểu tượng chung (chưa tìm ra hình của app): tìm lại khi app mở cửa sổ mới.
    tab_icon_misses: HashSet<String>,
    /// Cửa sổ đã thấy (để biết cửa sổ nào mới mở).
    tab_icon_seen: HashSet<u64>,
    /// Lần gần nhất đọc lại danh sách app cho biểu tượng tab (không đọc dồn dập).
    apps_reload_at: Option<Instant>,
    /// Gửi kết quả đọc ở luồng nền (danh sách app, biểu tượng menu) về vòng lặp chính.
    loaded_tx: channel::Sender<Loaded>,
    /// Lịch sử clipboard.
    clip: clipboard::Clip,
    /// Phần lẻ của lần cuộn bàn di chuột trên danh sách clipboard.
    clip_scroll_acc: f64,
    /// Các phần bar đọc lúc mở đã xong chưa (spinner trên bar), và lúc bar mở.
    startup: Startup,
    started: Instant,
    /// Màn hình compositor báo (trang Display), lúc hết giờ giữ chế độ vừa đổi, đang đếm ngược.
    outputs: Vec<ipc::OutputInfo>,
    display_deadline: Option<Instant>,
    display_ticking: bool,
    /// Nút clipboard trên bar đang vẽ ở trạng thái "đang mở".
    clip_button_open: bool,
    /// Phím bổ trợ đang giữ (Shift+Enter, Ctrl+C trên trang Clipboard).
    mods: smithay_client_toolkit::seat::keyboard::Modifiers,
    /// Dải tab khi phải cuộn: tab đầu đang hiện, số tab thấy (0: không cuộn), phần lẻ của lần lăn
    /// bàn di chuột; cửa sổ vừa được chọn thì đưa tab của nó vào tầm nhìn ở lần vẽ sau.
    tab_scroll: usize,
    tab_page: usize,
    tab_scroll_acc: f64,
    reveal_focused: bool,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Màu nhấn người dùng chọn (`accent = …` trong ~/.config/tre/config).
    ui_kit::palette::load_accent();
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Bar> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let surface = compositor.create_surface(&qh);
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, NoEvents).ok();
    let fractional_manager = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, NoEvents).ok();
    let (viewport, fractional) = match (&viewporter, &fractional_manager) {
        (Some(vp), Some(fm)) => (
            Some(vp.get_viewport(&surface, &qh, NoEvents)),
            Some(fm.get_fractional_scale(&surface, &qh, OnScale(Bar::scale_changed))),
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
    let (link, channel) = link::connect();
    let (backend, system_channel) = system::spawn();
    let (tray, tray_channel) = tray::spawn();
    let devices_channel = crate::services::devices::spawn();
    let (mpris, mpris_channel) = mpris::spawn();
    let (clip_tx, clip_channel) = channel::channel();
    let clip = clipboard::Clip::new(&globals, &qh, clip_tx);

    // Danh sách app (tên và biểu tượng cho tab, menu ứng dụng) và số lần mở từng app đọc ở luồng nền:
    // lúc vừa vào phiên, đĩa còn nguội, đọc hai trăm file .desktop mất vài giây trên ổ cứng quay, mà
    // khung đầu tiên của thanh bar không cần tới (vào phiên chưa có cửa sổ nào).
    let (loaded_tx, loaded_channel) = channel::channel();
    let first_load = loaded_tx.clone();
    std::thread::spawn(move || {
        let _ = first_load.send(Loaded::Counts(app_files::load_counts()));
        let _ = first_load.send(Loaded::Apps(app_files::load_all()));
    });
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
        clock: platform::time::clock(),
        hover: None,
        regions: Vec::new(),
        link: Box::new(link),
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
        panel_dirty: PanelDirty::Clean,
        night_hold: None,
        mpris,
        player: None,
        player_follow: None,
        launcher: None,
        menu: Launcher::default(),
        apps: Vec::new(),
        app_counts: HashMap::new(),
        app_icons: HashMap::new(),
        menu_icons_warming: false,
        menu_icons_tid: Arc::new(AtomicI32::new(0)),
        menu_icon_paths: HashMap::new(),
        icon_finder: None,
        menu_scroll: 0.0,
        app_names: HashMap::new(),
        app_icon_names: HashMap::new(),
        tab_icons: HashMap::new(),
        tab_icon_px: 0,
        tab_icon_finder: None,
        tab_icon_misses: HashSet::new(),
        tab_icon_seen: HashSet::new(),
        apps_reload_at: None,
        loaded_tx,
        clip,
        clip_scroll_acc: 0.0,
        startup: Startup::default(),
        started: Instant::now(),
        outputs: Vec::new(),
        display_deadline: None,
        display_ticking: false,
        clip_button_open: false,
        mods: Default::default(),
        tab_scroll: 0,
        tab_page: 0,
        tab_scroll_acc: 0.0,
        reveal_focused: true,
    };
    // Theo dõi clipboard của seat compositor đã báo (seat báo sau thì ở `new_seat`).
    if let Some(seat) = bar.seat_state.seats().next() {
        bar.clip_attach(&seat);
    }

    if let Some(channel) = channel {
        event_loop
            .handle()
            .insert_source(channel, |event, _, bar| match event {
                channel::Event::Msg(FromCompositor::State(mut state)) => {
                    if bar.night_hold.is_some_and(|t| Instant::now() < t) {
                        state.night_light.temperature = bar.state.night_light.temperature;
                    }
                    // Chỉ Night Light đổi (kéo thanh nhiệt độ): thanh bar không hiện nó, khỏi vẽ lại.
                    let only_night = {
                        let mut s = state.clone();
                        s.night_light = bar.state.night_light.clone();
                        s == bar.state
                    };
                    if state.focused != bar.state.focused || state.desk != bar.state.desk {
                        bar.reveal_focused = true;
                    }
                    // Màu nhấn vừa đổi (ở trang Accent color của bar này hay bar khác): vẽ lại cả.
                    let accent = ui_kit::palette::parse_hex(&state.accent);
                    let accent_changed = accent.is_some_and(|c| c != ui_kit::palette::accent());
                    if let Some(c) = accent {
                        ui_kit::palette::set_accent(c);
                    }
                    bar.state = state;
                    if accent_changed {
                        bar.redraw_all();
                    } else if !only_night {
                        bar.draw();
                    }
                    // Trang Windows đang mở: danh sách cửa sổ đổi theo (đóng, mở cửa sổ).
                    if bar.ui.page == crate::ui::panel::Page::Windows {
                        bar.draw_panel();
                    }
                }
                channel::Event::Msg(FromCompositor::Key(press)) => bar.media_key(press),
                channel::Event::Msg(FromCompositor::Toggle(t)) => match t.toggle {
                    ipc::BarSurface::Launcher => bar.toggle_launcher(),
                    ipc::BarSurface::Clipboard => bar.toggle_clipboard(),
                },
                channel::Event::Msg(FromCompositor::Outputs(outputs)) => bar.outputs_received(outputs),
                channel::Event::Msg(FromCompositor::Configure(result)) => bar.configure_received(result),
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
    // Bấm thông báo thiết bị vừa cắm: compositor mở Dolphin hoặc trình quản lý tệp mặc định (kèm mã
    // kích hoạt, cửa sổ ra trước).
    event_loop
        .handle()
        .insert_source(devices_channel, |event, _, bar| {
            if let channel::Event::Msg(launch) = event {
                bar.run_command(launch.command, launch.app_ids);
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(loaded_channel, |event, _, bar| {
            if let channel::Event::Msg(loaded) = event {
                match loaded {
                    Loaded::Apps(all) => bar.apps_loaded(all),
                    Loaded::Counts(counts) => bar.app_counts = counts,
                    Loaded::MenuIcons(found, finder) => bar.menu_icons_found(found, finder),
                }
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(clip_channel, |event, _, bar| {
            if let channel::Event::Msg(event) = event {
                bar.clip_event(event);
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
            let now = platform::time::clock();
            if now != bar.clock {
                bar.clock = now;
                bar.draw();
                bar.draw_panel();
            }
            TimeoutAction::ToDuration(Duration::from_secs(5))
        })
        .map_err(|e| e.error)?;
    // Spinner chờ các phần của bar đọc xong: vẽ lại bar mỗi bước của nó (12,5 lần một giây) tới khi
    // xong hết; lần vẽ cuối xoá spinner.
    event_loop
        .handle()
        .insert_source(Timer::immediate(), |_, _, bar| {
            bar.draw();
            if bar.startup.pending(bar.started.elapsed()) {
                TimeoutAction::ToDuration(crate::model::startup::STEP)
            } else {
                TimeoutAction::Drop
            }
        })
        .map_err(|e| e.error)?;

    while !bar.exit {
        event_loop.dispatch(None, &mut bar)?;
        bar.flush_panel();
    }
    Ok(())
}







