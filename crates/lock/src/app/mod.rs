#![cfg(target_os = "linux")]
//! Client ext-session-lock: xin khoá, dựng một bề mặt khoá trên mỗi màn hình, nhận phím, kiểm tra
//! mật khẩu ở một luồng riêng (PAM cố ý chờ vài giây khi sai), đúng thì mở khoá rồi thoát.
//!
//! Chương trình này có chết giữa chừng thì màn hình vẫn bị khoá (compositor lo); bấm phím bất kỳ
//! là compositor của distro mở lại nó.

mod wayland;

use std::time::Duration;

use smithay_client_toolkit::compositor::CompositorState;
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::calloop::channel::{self, Sender};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::WpFractionalScaleV1,
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::session_lock::{
    SessionLock, SessionLockState, SessionLockSurface,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::Shm;

use platform::secret::Secret;
use ui_kit::wl::{self, NoEvents, OnScale};

use crate::draw::{self, Fonts, Status};
use crate::pam;

/// Bề mặt khoá trên một màn hình.
struct View {
    output: wl_output::WlOutput,
    surface: SessionLockSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Cỡ logic compositor yêu cầu; (0, 0) khi chưa nhận configure.
    size: (u32, u32),
    scale: f32,
}

struct Locker {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    loop_handle: LoopHandle<'static, Locker>,

    lock: Option<SessionLock>,
    locked: bool,
    /// Mật khẩu đã đúng nhưng compositor chưa báo "đã khoá": mở khoá ngay khi nó báo.
    unlock_pending: bool,
    views: Vec<View>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    auth: Sender<Result<(), String>>,

    fonts: Fonts,
    login: String,
    display_name: String,
    password: Secret,
    status: Status,
    attempts: u32,
    caps_lock: bool,
    ctrl: bool,
    clock: String,
    date: String,
    exit: Option<i32>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Màu nhấn người dùng chọn (`accent = …` trong ~/.config/tre/config).
    ui_kit::palette::load_accent();
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Locker> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let lock_state = SessionLockState::new(&globals, &qh);
    let lock = lock_state
        .lock(&qh)
        .map_err(|_| "compositor không hỗ trợ khoá màn hình (giao thức ext-session-lock)")?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, NoEvents).ok();
    let fractional = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, NoEvents).ok();

    let fonts = Fonts::load().ok_or("không tìm thấy font nào để vẽ")?;
    let (auth, auth_rx) = channel::channel();
    event_loop
        .handle()
        .insert_source(auth_rx, |event, _, locker| {
            if let channel::Event::Msg(result) = event {
                locker.auth_done(result);
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, locker| {
            let now = platform::time::clock();
            if now != locker.clock {
                locker.clock = now;
                locker.date = platform::time::today();
                locker.draw_all();
            }
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|e| e.error)?;

    let (login, display_name) = crate::user::current_user();
    let mut locker = Locker {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        pool: SlotPool::new(1920 * 1080 * 4, &shm)?,
        shm,
        viewporter,
        fractional,
        loop_handle: event_loop.handle(),
        lock: Some(lock),
        locked: false,
        unlock_pending: false,
        views: Vec::new(),
        keyboard: None,
        auth,
        fonts,
        login,
        display_name,
        password: Secret::new(),
        status: Status::Idle,
        attempts: 0,
        caps_lock: false,
        ctrl: false,
        clock: platform::time::clock(),
        date: platform::time::today(),
        exit: None,
    };

    let code = loop {
        if let Some(code) = locker.exit {
            break code;
        }
        event_loop.dispatch(None, &mut locker)?;
    };
    // Gửi nốt yêu cầu mở khoá trước khi thoát.
    drop(locker);
    let _ = conn.roundtrip();
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

impl Locker {
    /// Dựng bề mặt khoá cho một màn hình.
    fn add_view(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let Some(lock) = &self.lock else { return };
        if self.views.iter().any(|v| v.output == output) {
            return;
        }
        let surface = self.compositor.create_surface(qh);
        // Tỉ lệ lẻ cần cả hai: fractional-scale báo tỉ lệ, viewport đặt cỡ logic cho ảnh.
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, qh, NoEvents));
        let fractional = match (&self.fractional, &viewport) {
            (Some(f), Some(_)) => Some(f.get_fractional_scale(&surface, qh, OnScale(Locker::scale_changed))),
            _ => None,
        };
        let scale = self.output_state.info(&output).map_or(1, |i| i.scale_factor.max(1)) as f32;
        let surface = lock.create_lock_surface(surface, &output, qh);
        self.views.push(View { output, surface, viewport, fractional, size: (0, 0), scale });
    }

    /// Compositor báo tỉ lệ mới cho bề mặt khoá của một màn hình.
    fn scale_changed(&mut self, proxy: &WpFractionalScaleV1, scale: f32) {
        if let Some(i) = self.views.iter().position(|v| v.fractional.as_ref() == Some(proxy)) {
            self.views[i].scale = scale;
            self.draw_view(i);
        }
    }

    fn draw_all(&mut self) {
        for i in 0..self.views.len() {
            self.draw_view(i);
        }
    }

    fn draw_view(&mut self, i: usize) {
        let Some(view) = self.views.get(i) else { return };
        let (w, h) = view.size;
        if w == 0 || h == 0 {
            return;
        }
        // Không có viewport thì ảnh phải đúng bằng cỡ logic × một tỉ lệ nguyên.
        let scale = ui_kit::scale::buffer_scale(view.scale, view.viewport.is_some());
        let frame = draw::View {
            time: &self.clock,
            date: &self.date,
            user: &self.display_name,
            typed: self.password.chars(),
            status: &self.status,
            caps_lock: self.caps_lock,
        };
        let canvas = draw::draw(&mut self.fonts, &frame, w, h, scale);
        let (bw, bh) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::opaque_buffer(&mut self.pool, &canvas) else { return };
        let surface = view.surface.wl_surface();
        wl::set_scale(surface, view.viewport.as_ref(), (w as i32, h as i32), scale);
        if buffer.attach_to(surface).is_ok() {
            surface.damage_buffer(0, 0, bw, bh);
            surface.commit();
        }
    }

    fn key(&mut self, event: KeyEvent) {
        if self.status == Status::Checking {
            return;
        }
        let k = event.keysym;
        if k == Keysym::Return || k == Keysym::KP_Enter {
            self.submit();
            return;
        }
        if k == Keysym::BackSpace {
            if self.ctrl { self.password.clear() } else { self.password.pop() }
        } else if k == Keysym::Escape || (self.ctrl && (k == Keysym::u || k == Keysym::U)) {
            self.password.clear();
        } else if let Some(text) = event.utf8.as_deref().filter(|t| !self.ctrl && !t.chars().any(char::is_control)) {
            self.password.push_str(text);
        } else {
            return;
        }
        self.status = if self.password.is_empty() { Status::Idle } else { Status::Typing };
        self.draw_all();
    }

    /// Enter: kiểm tra mật khẩu ở luồng riêng để màn hình vẫn vẽ "Đang kiểm tra…".
    fn submit(&mut self) {
        if self.password.is_empty() {
            return;
        }
        self.status = Status::Checking;
        self.draw_all();
        let mut password = self.password.take();
        let login = self.login.clone();
        let tx = self.auth.clone();
        std::thread::spawn(move || {
            let result = pam::authenticate(&login, &password);
            // Xoá trắng mật khẩu ngay sau khi kiểm tra.
            platform::secret::wipe_string(&mut password);
            let _ = tx.send(result);
        });
    }

    fn auth_done(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) if self.locked => self.unlock(),
            Ok(()) => self.unlock_pending = true,
            Err(message) => {
                self.attempts += 1;
                self.status = Status::Wrong { attempts: self.attempts, message };
                self.draw_all();
            }
        }
    }

    fn unlock(&mut self) {
        if let Some(lock) = self.lock.take() {
            lock.unlock();
        }
        self.views.clear();
        self.exit = Some(0);
    }
}
