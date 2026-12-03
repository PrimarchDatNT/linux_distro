#![cfg(target_os = "linux")]
//! Client Wayland: trên mỗi màn hình một bề mặt layer-shell lớp Overlay phủ kín và giữ bàn phím. Đăng
//! nhập qua greetd ở một luồng riêng (khi sai, PAM cố ý chờ vài giây; màn hình vẫn vẽ "Logging in…").
//! greetd nhận lệnh mở phiên thì thoát với mã 0; lỗi không gỡ được (mất greetd…) thì thoát với mã 1
//! để `tre-greeter-session` chuyển sang màn đăng nhập chữ (agreety).

mod wayland;

use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use smithay_client_toolkit::compositor::CompositorState;
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::calloop::channel::{self, Sender};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer};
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
use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface};
use smithay_client_toolkit::shm::Shm;
use smithay_client_toolkit::shm::slot::SlotPool;

use platform::secret::Secret;
use ui_kit::Region;
use ui_kit::wl::{self, NoEvents, OnScale};

use crate::draw::{self, Fonts, Hit, Power, Status};
use crate::greetd::{self, Failure};
use crate::memory::Memory;
use crate::sessions::Session;
use crate::users::User;

/// Bấm nút nguồn rồi không bấm lần hai trong chừng này thì thôi hỏi.
const CONFIRM_FOR: Duration = Duration::from_secs(4);

/// Bề mặt trên một màn hình.
struct View {
    output: wl_output::WlOutput,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Cỡ logic compositor yêu cầu; (0, 0) khi chưa nhận configure.
    size: (u32, u32),
    scale: f32,
    /// Chỗ bấm được của lần vẽ gần nhất (pixel logic).
    regions: Vec<Region<Hit>>,
}

/// Một lần đăng nhập gửi cho luồng nói chuyện với greetd.
struct Job {
    user: String,
    password: String,
    cmd: Vec<String>,
    env: Vec<String>,
}

/// Việc chạy nền đã xong.
enum Done {
    /// PAM nói gì đó trong lúc đăng nhập (máy quét vân tay…): hiện lên, vẫn đang đăng nhập.
    Note(String),
    Login(Result<(), Failure>),
    /// Mất kết nối với greetd: không đăng nhập tiếp được.
    Broken(String),
    Power(Power, Result<(), String>),
}

struct Greeter {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    loop_handle: LoopHandle<'static, Greeter>,

    views: Vec<View>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    jobs: mpsc::Sender<Job>,
    done: Sender<Done>,

    fonts: Fonts,
    users: Vec<User>,
    user: usize,
    sessions: Vec<Session>,
    session: usize,
    password: Secret,
    /// Đã bấm Enter một lần khi chưa gõ mật khẩu (đang hiện `EMPTY_PASSWORD_HINT`).
    empty_enter: bool,
    status: Status,
    attempts: u32,
    caps_lock: bool,
    ctrl: bool,
    shift: bool,
    clock: String,
    date: String,
    hover: Option<Hit>,
    confirm: Option<(Power, Instant)>,
    /// Đang đăng nhập hay đang gọi tắt máy: không nhận phím, không bấm nút.
    busy: bool,
    exit: Option<i32>,
    /// Lúc chương trình mở, tới khi hiện khung hình đầu (ghi vào log để biết bật máy mất bao lâu).
    started: Option<Instant>,
}

/// Luồng nói chuyện với greetd: mỗi lần đăng nhập một `Job`, giữ một kết nối suốt đời chương trình.
fn spawn_worker(mut conn: UnixStream, done: Sender<Done>) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        // Phiên dở dang của màn hình đăng nhập trước (sập giữa lúc đăng nhập) chặn lần đăng nhập đầu.
        if let Err(e) = greetd::cancel(&mut conn) {
            eprintln!("Không huỷ được phiên cũ của greetd: {e}");
        }
        for mut job in rx {
            let login = greetd::Login { user: &job.user, password: &job.password, cmd: &job.cmd, env: &job.env };
            let result = greetd::login(&mut conn, &login, &mut |text| {
                let _ = done.send(Done::Note(text.to_string()));
            });
            // Xoá trắng mật khẩu ngay sau khi gửi.
            platform::secret::wipe_string(&mut job.password);
            let msg = match result {
                Ok(r) => Done::Login(r),
                Err(e) => Done::Broken(e.to_string()),
            };
            if done.send(msg).is_err() {
                break;
            }
        }
    });
    tx
}

/// Tắt máy / khởi động lại qua logind (`systemctl`): tài khoản greeter đang ở phiên trước màn hình nên
/// polkit cho phép không cần mật khẩu.
fn spawn_power(power: Power, done: Sender<Done>) {
    std::thread::spawn(move || {
        let action = match power {
            Power::Restart => "reboot",
            Power::ShutDown => "poweroff",
        };
        let result = match std::process::Command::new("systemctl").args(["--no-ask-password", action]).output() {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(err.lines().next().unwrap_or("systemctl failed").trim().to_string())
            }
            Err(e) => Err(e.to_string()),
        };
        let _ = done.send(Done::Power(power, result));
    });
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let users = crate::users::load();
    let sessions = crate::sessions::load();
    if users.is_empty() {
        return Err("không có tài khoản nào đăng nhập được (/etc/passwd)".into());
    }
    if sessions.is_empty() {
        return Err("không có phiên Wayland nào (wayland-sessions/*.desktop)".into());
    }
    let sock = std::env::var_os("GREETD_SOCK").ok_or("thiếu GREETD_SOCK: chương trình này cần greetd mở")?;
    let conn = UnixStream::connect(&sock).map_err(|e| format!("không kết nối được greetd ({}): {e}", sock.to_string_lossy()))?;
    let (user, session) = crate::initial_choice(&users, &sessions, &Memory::load());

    let wl_conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&wl_conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Greeter> = EventLoop::try_new()?;
    WaylandSource::new(wl_conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, NoEvents).ok();
    let fractional = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, NoEvents).ok();
    let fonts = Fonts::load().ok_or("không tìm thấy font nào để vẽ")?;

    let (done, done_rx) = channel::channel();
    event_loop
        .handle()
        .insert_source(done_rx, |event, _, greeter| {
            if let channel::Event::Msg(done) = event {
                greeter.finished(done);
            }
        })
        .map_err(|e| e.error)?;
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, greeter| {
            greeter.tick();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|e| e.error)?;
    let jobs = spawn_worker(conn, done.clone());

    let mut greeter = Greeter {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        pool: SlotPool::new(1920 * 1080 * 4, &shm)?,
        shm,
        viewporter,
        fractional,
        loop_handle: event_loop.handle(),
        views: Vec::new(),
        keyboard: None,
        pointer: None,
        jobs,
        done,
        fonts,
        users,
        user,
        sessions,
        session,
        password: Secret::new(),
        empty_enter: false,
        status: Status::Idle,
        attempts: 0,
        caps_lock: false,
        ctrl: false,
        shift: false,
        clock: platform::time::clock(),
        date: platform::time::today(),
        hover: None,
        confirm: None,
        busy: false,
        exit: None,
        started: Some(started),
    };

    let code = loop {
        if let Some(code) = greeter.exit {
            break code;
        }
        event_loop.dispatch(None, &mut greeter)?;
    };
    drop(greeter);
    let _ = wl_conn.roundtrip();
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

impl Greeter {
    /// Dựng bề mặt cho một màn hình.
    fn add_view(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.views.iter().any(|v| v.output == output) {
            return;
        }
        let surface = self.compositor.create_surface(qh);
        // Tỉ lệ lẻ cần cả hai: fractional-scale báo tỉ lệ, viewport đặt cỡ logic cho ảnh.
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, qh, NoEvents));
        let fractional = match (&self.fractional, &viewport) {
            (Some(f), Some(_)) => Some(f.get_fractional_scale(&surface, qh, OnScale(Greeter::scale_changed))),
            _ => None,
        };
        let scale = self.output_state.info(&output).map_or(1, |i| i.scale_factor.max(1)) as f32;
        let layer = self.layer_shell.create_layer_surface(qh, surface, Layer::Overlay, Some("greeter"), Some(&output));
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.set_size(0, 0);
        // Commit đầu tiên chưa có ảnh; compositor trả lời bằng configure cho biết cỡ màn hình.
        layer.commit();
        self.views.push(View { output, layer, viewport, fractional, size: (0, 0), scale, regions: Vec::new() });
    }

    /// Compositor báo tỉ lệ mới cho bề mặt của một màn hình.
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
            name: &self.users[self.user].name,
            many_users: self.users.len() > 1,
            session: &self.sessions[self.session].name,
            many_sessions: self.sessions.len() > 1,
            typed: self.password.chars(),
            status: &self.status,
            caps_lock: self.caps_lock,
            hover: self.hover,
            confirm: self.confirm.map(|(p, _)| p),
        };
        let (canvas, regions) = draw::draw(&mut self.fonts, &frame, w, h, scale);
        let (bw, bh) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::opaque_buffer(&mut self.pool, &canvas) else { return };
        let view = &mut self.views[i];
        view.regions = regions;
        let surface = view.layer.wl_surface();
        wl::set_scale(surface, view.viewport.as_ref(), (w as i32, h as i32), scale);
        if buffer.attach_to(surface).is_ok() {
            surface.damage_buffer(0, 0, bw, bh);
            surface.commit();
            if let Some(started) = self.started.take() {
                let uptime = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| uptime_secs(&s));
                let since_boot = uptime.map(|u| format!(", {u:.1} giây sau khi bật máy")).unwrap_or_default();
                eprintln!("Đã hiện màn hình đăng nhập sau {} ms{since_boot}.", started.elapsed().as_millis());
            }
        }
    }

    /// Mỗi giây: đổi giờ trên đồng hồ, thôi hỏi lại nút nguồn đã chờ quá lâu.
    fn tick(&mut self) {
        let mut changed = false;
        let now = platform::time::clock();
        if now != self.clock {
            self.clock = now;
            self.date = platform::time::today();
            changed = true;
        }
        if self.confirm.is_some_and(|(_, at)| at.elapsed() >= CONFIRM_FOR) {
            self.confirm = None;
            changed = true;
        }
        if changed {
            self.draw_all();
        }
    }

    /// Chọn người dùng khác (`step` = ±1): mật khẩu đang gõ bỏ đi.
    fn step_user(&mut self, step: isize) {
        let n = self.users.len();
        if n < 2 {
            return;
        }
        self.user = (self.user as isize + step).rem_euclid(n as isize) as usize;
        self.password.clear();
        self.status = Status::Idle;
        self.attempts = 0;
    }

    fn step_session(&mut self, step: isize) {
        let n = self.sessions.len();
        if n < 2 {
            return;
        }
        self.session = (self.session as isize + step).rem_euclid(n as isize) as usize;
    }

    fn key(&mut self, event: KeyEvent) {
        if self.busy {
            return;
        }
        let k = event.keysym;
        self.confirm = None;
        if k == Keysym::Return || k == Keysym::KP_Enter {
            self.submit();
            return;
        }
        if k == Keysym::Up {
            self.step_user(-1);
        } else if k == Keysym::Down {
            self.step_user(1);
        } else if k == Keysym::F3 {
            self.step_session(if self.shift { -1 } else { 1 });
        } else if k == Keysym::BackSpace {
            if self.ctrl { self.password.clear() } else { self.password.pop() }
            self.status = if self.password.is_empty() { Status::Idle } else { Status::Typing };
        } else if k == Keysym::Escape || (self.ctrl && (k == Keysym::u || k == Keysym::U)) {
            self.password.clear();
            self.status = Status::Idle;
        } else if let Some(text) = event.utf8.as_deref().filter(|t| !self.ctrl && !t.is_empty() && !t.chars().any(char::is_control)) {
            self.password.push_str(text);
            self.status = Status::Typing;
        } else {
            return;
        }
        self.empty_enter = false;
        self.draw_all();
    }

    fn click(&mut self, hit: Option<Hit>) {
        if self.busy {
            return;
        }
        let confirm = self.confirm.take();
        self.empty_enter = false;
        match hit {
            Some(Hit::PrevUser) => self.step_user(-1),
            Some(Hit::NextUser) => self.step_user(1),
            Some(Hit::Session) => self.step_session(1),
            Some(Hit::Power(p)) if confirm.is_some_and(|(c, _)| c == p) => {
                self.busy = true;
                self.status = Status::Note(match p {
                    Power::Restart => "Restarting…".into(),
                    Power::ShutDown => "Shutting down…".into(),
                });
                spawn_power(p, self.done.clone());
            }
            Some(Hit::Power(p)) => self.confirm = Some((p, Instant::now())),
            None => {}
        }
        self.draw_all();
    }

    fn hover_at(&mut self, i: usize, x: f32, y: f32) {
        let hover = self.views.get(i).and_then(|v| ui_kit::hit_test(&v.regions, x, y));
        if hover != self.hover {
            self.hover = hover;
            self.draw_all();
        }
    }

    /// Enter: gửi người dùng, mật khẩu, phiên cho luồng nói chuyện với greetd. Chưa gõ mật khẩu thì
    /// lần đầu chỉ hỏi lại (`EMPTY_PASSWORD_HINT`): tài khoản có mật khẩu thì một lần gửi rỗng cũng bị
    /// pam_faillock tính là sai; Enter lần nữa mới gửi (tài khoản không mật khẩu, máy quét vân tay).
    fn submit(&mut self) {
        if self.password.is_empty() && !self.empty_enter {
            self.empty_enter = true;
            self.status = Status::Hint(crate::EMPTY_PASSWORD_HINT.into());
            self.draw_all();
            return;
        }
        self.empty_enter = false;
        let session = &self.sessions[self.session];
        let job = Job {
            user: self.users[self.user].login.clone(),
            password: self.password.take(),
            cmd: crate::session_command(session, std::path::Path::new(crate::LOGIN_SHELL).is_file()),
            env: session.env(),
        };
        if let Err(mpsc::SendError(mut job)) = self.jobs.send(job) {
            // Luồng đã dừng nên không ai xoá trắng mật khẩu nữa.
            platform::secret::wipe_string(&mut job.password);
            self.finished(Done::Broken("luồng greetd đã dừng".into()));
            return;
        }
        self.busy = true;
        self.status = Status::Checking(None);
        self.draw_all();
    }

    fn finished(&mut self, done: Done) {
        if !matches!(done, Done::Note(_)) {
            self.busy = false;
        }
        match done {
            Done::Note(text) => {
                if !(self.busy && matches!(self.status, Status::Checking(_))) {
                    return;
                }
                self.status = Status::Checking(Some(text));
            }
            Done::Login(Ok(())) => {
                eprintln!("Đăng nhập {} vào phiên {}.", self.users[self.user].login, self.sessions[self.session].id);
                Memory { user: Some(self.users[self.user].login.clone()), session: Some(self.sessions[self.session].id.clone()) }.save();
                // Báo `tre-greeter-session` rằng greetd đã nhận phiên: compositor có thoát lỗi lúc dọn
                // dẹp thì cũng không chuyển sang màn đăng nhập chữ.
                if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
                    let _ = std::fs::write(std::path::Path::new(&dir).join(crate::DONE_FILE), "");
                }
                self.exit = Some(0);
                return;
            }
            Done::Login(Err(Failure::Denied { message })) => {
                self.attempts += 1;
                self.status = Status::Wrong { attempts: self.attempts, message };
            }
            Done::Login(Err(Failure::Unsupported(question))) => {
                eprintln!("PAM hỏi thêm: {question}");
                self.status = Status::Problem(format!("{question}: log in on a text console (Ctrl+Alt+F2)"));
            }
            Done::Login(Err(Failure::Other(e))) => {
                eprintln!("greetd: {e}");
                self.status = Status::Problem(format!("Could not log in: {e}"));
            }
            Done::Broken(e) => {
                eprintln!("Mất kết nối với greetd: {e}");
                self.exit = Some(1);
                return;
            }
            Done::Power(power, Ok(())) => {
                eprintln!("Đã gọi {power:?}.");
                // Máy đang tắt / khởi động lại: giữ màn hình như cũ.
                self.busy = true;
                return;
            }
            Done::Power(power, Err(e)) => {
                eprintln!("Không {power:?} được: {e}");
                let what = match power {
                    Power::Restart => "restart",
                    Power::ShutDown => "shut down",
                };
                self.status = Status::Problem(format!("Could not {what}: {e}"));
            }
        }
        self.draw_all();
    }
}

/// Số giây máy đã chạy, từ nội dung /proc/uptime ("123.45 456.78").
fn uptime_secs(proc_uptime: &str) -> Option<f64> {
    proc_uptime.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn uptime_is_first_field() {
        assert_eq!(super::uptime_secs("48.27 90.11\n"), Some(48.27));
        assert_eq!(super::uptime_secs(""), None);
    }
}
