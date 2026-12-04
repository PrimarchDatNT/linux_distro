#![cfg(target_os = "linux")]
//! Cửa sổ của `tre-perf` (xdg-shell, thanh tiêu đề do compositor vẽ), vẽ bằng CPU như thanh bar.
//!
//! Để ít ảnh hưởng tới chính số liệu đang đo: chỉ vẽ lại khi có dữ liệu mới (4 lần mỗi giây), khi rê
//! chuột hay bấm; mỗi lần vẽ chờ compositor báo đã hiện (frame callback) mới vẽ tiếp, nên cửa sổ
//! bị che hay ở desktop khác thì không vẽ. Tạm dừng thì thôi hỏi compositor, không vẽ gì nữa.

mod wayland;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData};
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::calloop::channel;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_keyboard::WlKeyboard;
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1::WpFractionalScaleV1,
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use smithay_client_toolkit::seat::pointer::ThemedPointer;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::xdg::window::{Window, WindowDecorations};
use smithay_client_toolkit::shm::Shm;
use smithay_client_toolkit::shm::slot::SlotPool;

use ui_kit::Region;
use ui_kit::wl::{self, NoEvents, OnScale};

use crate::draw::{self, Fonts, Hit};
use crate::model::Timeline;
use crate::poll::{self, Msg};

/// Dòng báo (đã lưu tệp…) hiện chừng này rồi tự tắt.
const NOTICE_FOR: Duration = Duration::from_secs(6);

pub struct Perf {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    _viewporter: Option<WpViewporter>,
    _fractional_manager: Option<WpFractionalScaleManagerV1>,
    loop_handle: LoopHandle<'static, Perf>,
    qh: QueueHandle<Perf>,
    conn: Connection,

    /// Cỡ logic của cửa sổ và tỉ lệ màn hình.
    size: (u32, u32),
    scale: f32,
    configured: bool,
    /// Đã gắn ảnh, chờ compositor báo đã hiện mới vẽ tiếp; `dirty`: có thay đổi trong lúc chờ.
    frame_pending: bool,
    dirty: bool,
    pointer: Option<ThemedPointer>,
    /// Con trỏ đang là bàn tay (trên nút bấm được).
    hand: bool,
    keyboard: Option<WlKeyboard>,
    ctrl: bool,

    fonts: Fonts,
    timeline: Timeline,
    /// Màn hình đang xem (`None`: màn hình vẽ nhiều nhất).
    output: Option<u8>,
    span: f64,
    paused: Arc<AtomicBool>,
    /// Cạnh phải trục thời gian lúc bấm tạm dừng.
    frozen_end: Option<f64>,
    pointer_pos: Option<(f32, f32)>,
    regions: Vec<Region<Hit>>,
    connected: bool,
    notice: Option<String>,
    /// Đếm số lần đặt dòng báo: hẹn giờ tắt của dòng cũ không tắt dòng mới.
    notice_id: u64,
    exit: bool,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Màu nhấn người dùng chọn (`accent = …` trong ~/.config/tre/config).
    ui_kit::palette::load_accent();
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Perf> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let xdg = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, NoEvents).ok();
    let fractional_manager = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, NoEvents).ok();
    let fonts = Fonts::load().ok_or("không tìm thấy font nào để vẽ")?;

    let surface = compositor.create_surface(&qh);
    // Tỉ lệ lẻ cần cả hai: fractional-scale báo tỉ lệ, viewport đặt cỡ logic cho ảnh.
    let viewport = viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, NoEvents));
    let fractional = match (&fractional_manager, &viewport) {
        (Some(f), Some(_)) => Some(f.get_fractional_scale(&surface, &qh, OnScale(Perf::scale_changed))),
        _ => None,
    };
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title("TRE Performance");
    window.set_app_id("tre-perf");
    window.set_min_size(Some(draw::MIN_SIZE));
    window.commit();

    let paused = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel::channel();
    poll::spawn(move |msg| tx.send(msg).is_ok(), paused.clone());
    event_loop
        .handle()
        .insert_source(rx, |event, _, perf| {
            if let channel::Event::Msg(msg) = event {
                perf.on_msg(msg);
            }
        })
        .map_err(|e| e.error)?;

    let mut perf = Perf {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        pool: SlotPool::new(1100 * 720 * 4, &shm)?,
        shm,
        window,
        viewport,
        fractional,
        _viewporter: viewporter,
        _fractional_manager: fractional_manager,
        loop_handle: event_loop.handle(),
        qh: qh.clone(),
        conn,
        size: draw::DEFAULT_SIZE,
        scale: 1.0,
        configured: false,
        frame_pending: false,
        dirty: false,
        pointer: None,
        hand: false,
        keyboard: None,
        ctrl: false,
        fonts,
        timeline: Timeline::default(),
        output: None,
        span: 10.0,
        paused,
        frozen_end: None,
        pointer_pos: None,
        regions: Vec::new(),
        connected: false,
        notice: None,
        notice_id: 0,
        exit: false,
    };
    while !perf.exit {
        event_loop.dispatch(None, &mut perf)?;
    }
    Ok(())
}

impl Perf {
    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Connected => {
                self.timeline.clear();
                self.connected = true;
                self.frozen_end = None;
                self.paused.store(false, Ordering::Relaxed);
                self.notice = None;
            }
            Msg::Trace(trace) => self.timeline.apply(trace),
            Msg::Lost(why) => {
                self.connected = false;
                self.set_notice(why);
            }
        }
        self.redraw();
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn current_output(&self) -> u8 {
        let n = self.timeline.outputs.len().max(1) as u8;
        self.output.unwrap_or_else(|| self.timeline.busiest_output(self.span)) % n
    }

    /// Compositor báo tỉ lệ mới (fractional-scale).
    fn scale_changed(&mut self, _: &WpFractionalScaleV1, scale: f32) {
        self.scale = scale;
        self.redraw();
    }

    /// Vẽ lại ngay, hoặc ngay khi compositor báo đã hiện ảnh trước.
    fn redraw(&mut self) {
        if !self.configured {
            return;
        }
        if self.frame_pending {
            self.dirty = true;
            return;
        }
        self.dirty = false;
        let (w, h) = self.size;
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let end = self.frozen_end.unwrap_or(self.timeline.now);
        let view = draw::View {
            timeline: &self.timeline,
            output: self.current_output(),
            span: self.span,
            end,
            paused: self.is_paused(),
            connected: self.connected,
            pointer: self.pointer_pos,
            notice: self.notice.as_deref(),
        };
        let drawn = draw::draw(&mut self.fonts, &view, w, h, scale);
        self.regions = drawn.regions;
        let canvas = drawn.canvas;
        let (bw, bh) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::opaque_buffer(&mut self.pool, &canvas) else { return };
        let surface = self.window.wl_surface();
        wl::set_scale(surface, self.viewport.as_ref(), (w as i32, h as i32), scale);
        if buffer.attach_to(surface).is_ok() {
            surface.damage_buffer(0, 0, bw, bh);
            surface.frame(&self.qh, FrameCallbackData(surface.clone()));
            self.frame_pending = true;
            surface.commit();
        }
    }

    fn click(&mut self, hit: Hit) {
        match hit {
            Hit::Output => {
                let n = self.timeline.outputs.len().max(1) as u8;
                self.output = Some((self.current_output() + 1) % n);
            }
            Hit::Span(secs) => self.span = secs as f64,
            Hit::Pause => self.toggle_pause(),
            Hit::Save => self.save(),
        }
        self.redraw();
    }

    fn toggle_pause(&mut self) {
        let paused = !self.is_paused();
        self.paused.store(paused, Ordering::Relaxed);
        self.frozen_end = paused.then_some(self.timeline.now);
    }

    /// Lưu những gì đang giữ (tối đa 60 giây) ra `~/.local/state/tre/perf/trace-<giờ>.json`.
    fn save(&mut self) {
        let dir = platform::xdg::app_state_dir().map(|d| d.join("perf"));
        let name = chrono::Local::now().format("trace-%Y%m%d-%H%M%S.json").to_string();
        let result = dir.ok_or_else(|| "no state folder".to_string()).and_then(|dir| {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(name);
            std::fs::write(&path, ipc::encode(&self.timeline.to_trace())).map_err(|e| e.to_string())?;
            Ok(path)
        });
        let notice = match result {
            Ok(path) => {
                let shown = match std::env::var_os("HOME").map(std::path::PathBuf::from) {
                    Some(home) if path.starts_with(&home) => format!("~/{}", path.strip_prefix(&home).unwrap_or(&path).display()),
                    _ => path.display().to_string(),
                };
                format!("Saved {shown}")
            }
            Err(e) => format!("Couldn't save: {e}"),
        };
        self.set_notice(notice);
    }

    fn set_notice(&mut self, text: String) {
        self.notice_id += 1;
        let id = self.notice_id;
        self.notice = Some(text);
        let _ = self.loop_handle.insert_source(Timer::from_duration(NOTICE_FOR), move |_, _, perf| {
            if perf.notice_id == id && perf.connected {
                perf.notice = None;
                perf.redraw();
            }
            TimeoutAction::Drop
        });
    }

    fn key(&mut self, event: KeyEvent) {
        match event.keysym {
            Keysym::space => self.toggle_pause(),
            Keysym::s | Keysym::S if self.ctrl => self.save(),
            Keysym::w | Keysym::W | Keysym::q | Keysym::Q if self.ctrl => {
                self.exit = true;
                return;
            }
            Keysym::_1 => self.span = 10.0,
            Keysym::_3 => self.span = 30.0,
            _ => return,
        }
        self.redraw();
    }
}
