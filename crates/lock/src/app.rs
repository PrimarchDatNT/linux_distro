#![cfg(target_os = "linux")]
//! Client ext-session-lock: xin khoá, dựng một bề mặt khoá trên mỗi màn hình, nhận phím, kiểm tra
//! mật khẩu ở một luồng riêng (PAM cố ý chờ vài giây khi sai), đúng thì mở khoá rồi thoát.
//!
//! Chương trình này có chết giữa chừng thì màn hình vẫn bị khoá (compositor lo); bấm phím bất kỳ
//! là compositor của distro mở lại nó.

use std::time::Duration;

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel::{self, Sender};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_seat, wl_shm, wl_surface};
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
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface, SessionLockSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};

use crate::draw::{self, Fonts, Status};
use crate::pam;

/// Mật khẩu đang gõ. Cấp sẵn chỗ để chuỗi không phải chuyển chỗ (để lại bản sao cũ trong bộ nhớ),
/// và xoá trắng mỗi khi bỏ đi.
struct Secret(String);

impl Secret {
    fn new() -> Self {
        Self(String::with_capacity(256))
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn chars(&self) -> usize {
        self.0.chars().count()
    }

    fn push_str(&mut self, s: &str) {
        self.0.push_str(s);
    }

    /// Bỏ ký tự cuối, xoá trắng các byte của nó.
    fn pop(&mut self) {
        let old = self.0.len();
        if self.0.pop().is_some() {
            let new = self.0.len();
            // An toàn: các byte [new, old) vẫn nằm trong vùng đã cấp của chuỗi.
            unsafe {
                let p = self.0.as_mut_vec().as_mut_ptr();
                for i in new..old {
                    std::ptr::write_volatile(p.add(i), 0);
                }
            }
        }
    }

    fn clear(&mut self) {
        // An toàn: ghi 0 vào các byte hiện có, chuỗi vẫn là UTF-8 hợp lệ trước khi bị cắt về rỗng.
        pam::wipe(unsafe { self.0.as_bytes_mut() });
        self.0.clear();
    }

    /// Lấy mật khẩu ra (để kiểm tra), để lại một chuỗi rỗng.
    fn take(&mut self) -> String {
        std::mem::replace(&mut self.0, String::with_capacity(256))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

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

/// Dữ liệu cho các đối tượng viewporter / fractional-scale (sctk không có sẵn).
struct ScaleData;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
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
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ScaleData).ok();
    let fractional = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ScaleData).ok();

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
            let now = crate::clock();
            if now != locker.clock {
                locker.clock = now;
                locker.date = crate::date();
                locker.draw_all();
            }
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|e| e.error)?;

    let (login, display_name) = crate::current_user();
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
        clock: crate::clock(),
        date: crate::date(),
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
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, qh, ScaleData));
        let fractional = match (&self.fractional, &viewport) {
            (Some(f), Some(_)) => Some(f.get_fractional_scale(&surface, qh, ScaleData)),
            _ => None,
        };
        let scale = self.output_state.info(&output).map_or(1, |i| i.scale_factor.max(1)) as f32;
        let surface = lock.create_lock_surface(surface, &output, qh);
        self.views.push(View { output, surface, viewport, fractional, size: (0, 0), scale });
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
        let scale = if view.viewport.is_some() { view.scale } else { view.scale.round().max(1.0) };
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
        let Ok((buffer, data)) = self.pool.create_buffer(bw, bh, bw * 4, wl_shm::Format::Xrgb8888) else {
            eprintln!("Không cấp được bộ nhớ cho ảnh {bw}×{bh}");
            return;
        };
        // Xrgb8888 little-endian: B, G, R, X.
        for (dst, src) in data.chunks_exact_mut(4).zip(canvas.pixels.chunks_exact(3)) {
            dst.copy_from_slice(&[src[2], src[1], src[0], 0xff]);
        }
        let surface = view.surface.wl_surface();
        match &view.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(w as i32, h as i32);
            }
            None => surface.set_buffer_scale(scale as i32),
        }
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
            // An toàn: ghi 0 vào các byte hiện có, chuỗi vẫn là UTF-8 hợp lệ.
            pam::wipe(unsafe { password.as_bytes_mut() });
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

impl SessionLockHandler for Locker {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.locked = true;
        if self.unlock_pending {
            self.unlock();
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        if self.locked {
            eprintln!("Compositor đã bỏ khoá màn hình.");
            self.exit = Some(0);
        } else {
            eprintln!("Compositor từ chối khoá màn hình (có thể đang có chương trình khoá khác).");
            self.exit = Some(1);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        if let Some(i) = self.views.iter().position(|v| v.surface.wl_surface() == surface.wl_surface()) {
            self.views[i].size = configure.new_size;
            self.draw_view(i);
        }
    }
}

impl CompositorHandler for Locker {
    /// Compositor không có fractional-scale: dùng tỉ lệ nguyên nó báo.
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, factor: i32) {
        if let Some(i) = self.views.iter().position(|v| v.surface.wl_surface() == surface && v.fractional.is_none()) {
            self.views[i].scale = factor.max(1) as f32;
            self.draw_view(i);
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Locker {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    /// Màn hình mới (kể cả các màn hình có sẵn lúc mở): dựng bề mặt khoá cho nó.
    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_view(qh, output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.views.retain(|v| v.output != output);
    }
}

impl SeatHandler for Locker {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(|locker: &mut Locker, _: &wl_keyboard::WlKeyboard, event: KeyEvent| locker.key(event));
            match self.seat_state.get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(), repeat) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => eprintln!("Không nhận được bàn phím: {e}"),
            }
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Locker {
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
        self.key(event);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.key(event);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.ctrl = modifiers.ctrl;
        if modifiers.caps_lock != self.caps_lock {
            self.caps_lock = modifiers.caps_lock;
            self.draw_all();
        }
    }
}

impl ShmHandler for Locker {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch2<WpViewporter, Locker> for ScaleData {
    fn event(&self, _: &mut Locker, _: &WpViewporter, _: <WpViewporter as Proxy>::Event, _: &Connection, _: &QueueHandle<Locker>) {}
}

impl Dispatch2<WpViewport, Locker> for ScaleData {
    fn event(&self, _: &mut Locker, _: &WpViewport, _: <WpViewport as Proxy>::Event, _: &Connection, _: &QueueHandle<Locker>) {}
}

impl Dispatch2<WpFractionalScaleManagerV1, Locker> for ScaleData {
    fn event(
        &self,
        _: &mut Locker,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Locker>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, Locker> for ScaleData {
    /// Compositor báo tỉ lệ (đơn vị 1/120) cho bề mặt khoá của một màn hình.
    fn event(
        &self,
        locker: &mut Locker,
        proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Locker>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if let Some(i) = locker.views.iter().position(|v| v.fractional.as_ref() == Some(proxy)) {
                locker.views[i].scale = scale as f32 / 120.0;
                locker.draw_view(i);
            }
        }
    }
}

delegate_registry!(Locker);

impl ProvidesRegistryState for Locker {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Locker);
