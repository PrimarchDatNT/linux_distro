//! Dựng compositor và nối các tầng lại: đọc tham số, dựng `Comp`, chọn backend, mở thanh bar, chạy
//! các chương trình của phiên, rồi chạy vòng sự kiện.

#[cfg(target_os = "linux")]
mod accent_cli;
pub mod cli;
pub mod output_cli;
#[cfg(not(target_os = "linux"))]
pub mod preview;
#[cfg(target_os = "linux")]
mod session;
pub mod stats_cli;

#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
#[cfg(target_os = "linux")]
use smithay::reexports::calloop::{EventLoop, LoopHandle};
#[cfg(target_os = "linux")]
use smithay::reexports::wayland_server::Display;

#[cfg(target_os = "linux")]
use crate::domain::{config::Config, input::Mod};
#[cfg(target_os = "linux")]
use crate::state::{Comp, LoopData, lock::LockCommand};
#[cfg(target_os = "linux")]
use cli::{Args, BarChoice};

#[cfg(target_os = "linux")]
type Error = Box<dyn std::error::Error>;

/// Cỡ bộ đệm gửi tối đa cho mỗi app (xem chỗ tạo `Display`).
#[cfg(target_os = "linux")]
const CLIENT_BUFFER_MAX: usize = 4 * 1024 * 1024;

/// Chờ thanh bar vẽ khung đầu tiên tối đa bấy lâu rồi mở các app tự khởi động (bar không lên được).
#[cfg(target_os = "linux")]
const AUTOSTART_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Chạy `tre`: lệnh phụ (`--stats`, `--accent`, `--output`) thì làm rồi thoát; không thì dựng
/// compositor, mở phiên, chạy vòng sự kiện tới khi dừng. Thứ tự các bước có ý nghĩa: biến môi
/// trường chỉ đặt được khi còn một luồng, nên mọi thứ chạy thêm luồng (zbus) mở sau đó.
#[cfg(target_os = "linux")]
pub fn run() -> Result<(), Error> {
    if let Some(result) = subcommand() {
        return result;
    }
    init_logging();
    let setup = Setup::read()?;
    // Màu nhấn trong cấu hình: viền cửa sổ, vạch chia ô (bar tự đọc của nó).
    ui_kit::palette::set_accent(setup.config.accent.unwrap_or(ui_kit::palette::ACCENT_DEFAULT));
    let Setup { hardware, mod_key, command, greeter, bar, config, lock_command, lock_after } = setup;
    let normal = greeter.is_none();

    let mut event_loop: EventLoop<'static, LoopData> = EventLoop::try_new()?;
    let (mut data, ipc_path) = new_comp(&mut event_loop, mod_key, config, lock_command, normal)?;
    start_backend(&mut event_loop, &mut data, hardware, normal)?;
    if normal {
        start_session(&mut data.state, hardware);
    }
    // Thanh bar sập thì tự mở lại; chương trình con nào thoát thì dọn (xem services/process.rs).
    let bar = bar.map(crate::services::process::Bar::start);
    let has_bar = bar.is_some();
    if !has_bar && normal {
        eprintln!("Không mở thanh bar (không tìm thấy tre-bar, hoặc có --no-bar).");
    }
    every_second(&event_loop.handle(), bar);
    if hardware && normal {
        // Dịch vụ D-Bus cho Spectacle (chụp màn hình). Mở sau mọi lần đặt biến môi trường ở trên:
        // zbus chạy thêm luồng, mà đặt biến môi trường chỉ an toàn khi còn một luồng.
        crate::services::screenshot::start(&event_loop.handle());
        schedule_autostart(&event_loop.handle(), &mut data.state, has_bar);
        // Tự khoá khi không dùng máy (chạy lồng thì để desktop bên ngoài lo việc này).
        if lock_after > 0 {
            schedule_idle_lock(&event_loop.handle());
        }
    }
    if let Some(cmd) = command {
        session::spawn(&mut *data.state.launcher, Path::new("sh"), &["-c", &cmd]);
    }
    let greeter_exit = greeter.as_deref().map(|path| watch_greeter(&event_loop.handle(), path)).transpose()?;

    event_loop.run(None, &mut data, |data| {
        data.state.space.refresh();
        data.state.popups.cleanup();
        if data.state.clients_gone.swap(false, std::sync::atomic::Ordering::Relaxed) {
            data.state.refresh_selection();
        }
        let _ = data.display_handle.flush_clients();
    })?;
    if let Some(path) = &ipc_path {
        let _ = std::fs::remove_file(path);
    }
    if let Some(exited) = greeter_exit {
        let code = greeter_exit_code(exited.get());
        // Trả màn hình, bàn phím cho phiên sắp mở trước khi thoát.
        drop(data);
        drop(event_loop);
        if code != 0 {
            std::process::exit(code);
        }
    }
    Ok(())
}

/// Lệnh phụ của `tre` (hỏi / đổi phiên đang chạy rồi thoát); `None` nếu không phải lệnh phụ.
#[cfg(target_os = "linux")]
fn subcommand() -> Option<Result<(), Error>> {
    let rest = || -> Vec<String> { std::env::args().skip(2).collect() };
    match std::env::args().nth(1)?.as_str() {
        // `tre --stats …`: hỏi số liệu hiệu năng của phiên đang chạy (stats_cli.rs).
        "--stats" => Some(stats_cli::cli(&rest())),
        // `tre --accent [màu]`: xem / đổi màu nhấn của theme (accent_cli.rs).
        "--accent" => Some(exit_on_error("--accent", accent_cli::cli(&rest()))),
        // `tre --output …`: xem / đổi chế độ hiển thị, tỉ lệ của phiên đang chạy (output_cli.rs).
        "--output" => Some(exit_on_error("--output", output_cli::cli(&rest()))),
        _ => None,
    }
}

/// Lỗi của lệnh phụ `name`: in ra rồi thoát với mã 1.
#[cfg(target_os = "linux")]
fn exit_on_error(name: &str, result: Result<(), Error>) -> Result<(), Error> {
    if let Err(e) = result {
        eprintln!("tre {name}: {e}");
        std::process::exit(1);
    }
    Ok(())
}

/// Log (`tracing`): lọc theo `RUST_LOG` nếu có.
#[cfg(target_os = "linux")]
fn init_logging() {
    if let Ok(filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}

/// Những gì đọc từ tham số dòng lệnh và cấu hình lúc khởi động.
#[cfg(target_os = "linux")]
struct Setup {
    hardware: bool,
    mod_key: Mod,
    /// `-c lệnh`.
    command: Option<String>,
    /// Màn hình đăng nhập (greetd): chỉ chạy chương trình đăng nhập này, xem
    /// `services::process::Greeter`.
    greeter: Option<PathBuf>,
    /// Thanh bar sẽ mở.
    bar: Option<PathBuf>,
    config: Config,
    lock_command: Option<LockCommand>,
    /// Tự khoá sau chừng này giây không dùng máy; 0: không tự khoá.
    lock_after: u64,
}

#[cfg(target_os = "linux")]
impl Setup {
    fn read() -> Result<Self, Error> {
        let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        let args = Args::parse(std::env::args().skip(1), nested)?;
        let (hardware, mod_key, command) = (args.hardware, args.mod_key(), args.command.clone());
        let greeter = args.greeter.clone();
        let normal = greeter.is_none();
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
        // Chương trình đi kèm: cạnh file chạy này (bản cài), trong PATH, hoặc tên lúc dựng (cargo).
        let companion = |installed: &str, dev: &str| -> Option<PathBuf> {
            exe_dir
                .as_ref()
                .map(|d| d.join(installed))
                .filter(|p| p.is_file())
                .or_else(|| platform::path::find_in_path(installed))
                .or_else(|| exe_dir.as_ref().map(|d| d.join(dev)).filter(|p| p.is_file()))
        };
        let bar = match args.bar {
            BarChoice::Companion => companion("tre-bar", "bar"),
            BarChoice::Path(p) => Some(p),
            BarChoice::None => None,
        };
        let config = Config::load();
        // Màn hình đăng nhập không khoá màn hình (chưa ai đăng nhập).
        let lock_command = match &config.lock_command {
            _ if !normal => None,
            Some(cmd) => Some(LockCommand::Shell(cmd.clone())),
            None => companion("tre-lock", "lock").map(LockCommand::Program),
        };
        let lock_after = if normal { config.lock_after_secs } else { 0 };
        Ok(Self { hardware, mod_key, command, greeter, bar, config, lock_command, lock_after })
    }
}

/// Dựng `Comp` cùng `Display` của nó; mở socket IPC (trừ màn hình đăng nhập) và báo đường dẫn của nó
/// cho mọi app mở từ đây qua biến môi trường. Trả về cả đường dẫn socket, để xoá khi thoát.
#[cfg(target_os = "linux")]
fn new_comp(
    event_loop: &mut EventLoop<'static, LoopData>,
    mod_key: Mod,
    config: Config,
    lock_command: Option<LockCommand>,
    normal: bool,
) -> Result<(LoopData, Option<PathBuf>), Error> {
    let display: Display<Comp> = Display::new()?;
    // Bộ đệm gửi cho mỗi app tối đa 4 MB (mặc định 4 KB). App đứng hình vài giây (Slack chờ D-Bus 25
    // giây khi hiện thông báo…) trong lúc chuột di qua là đầy 4 KB, và thư viện Wayland ngắt kết nối
    // của app: cửa sổ biến mất. Bộ đệm chỉ lớn lên khi app chậm đọc.
    display.handle().set_default_max_buffer_size(CLIENT_BUFFER_MAX);
    let display_handle = display.handle();
    let launcher = Box::new(crate::services::process::Children::default());
    let mut state = Comp::new(event_loop, display, mod_key, config, lock_command, launcher);
    state.greeter = !normal;

    // Màn hình đăng nhập không mở socket IPC: không ai cần, và lệnh `quit` qua đó làm compositor thoát
    // mã 0, mà greeter-session coi mã 0 là đã đăng nhập (không chuyển sang màn đăng nhập chữ).
    let ipc_path = if normal { Some(crate::services::ipc_server::init(event_loop, &mut state)?) } else { None };
    // An toàn: lúc này chương trình mới chạy một luồng. Mọi app mở từ đây đều thấy biến này (màn hình
    // đăng nhập: không thấy socket của compositor nào khác, kể cả khi chạy lồng trong một phiên TRE).
    match &ipc_path {
        Some(path) => unsafe { std::env::set_var(ipc::ENV, path) },
        None => unsafe { std::env::remove_var(ipc::ENV) },
    }
    Ok((LoopData { state, display_handle }, ipc_path))
}

/// Chạy thẳng trên phần cứng (udev) hay lồng trong một desktop khác (winit). Trên phần cứng còn đặt
/// biến môi trường của phiên và thiết lập chữ chung (còn một luồng).
#[cfg(target_os = "linux")]
fn start_backend(event_loop: &mut EventLoop<'static, LoopData>, data: &mut LoopData, hardware: bool, normal: bool) -> Result<(), Error> {
    if hardware {
        crate::backend::udev::init_udev(event_loop, data)?;
        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", &data.state.socket_name);
            if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
                std::env::set_var("XDG_CURRENT_DESKTOP", platform::desktop_entry::DESKTOP);
            }
        }
        // Chữ của TRE và của app khử răng cưa cùng một kiểu: theo KDE, KDE chưa đặt thì theo màn hình
        // đầu tiên (đã dò ở init_udev). Đặt biến môi trường: trước khi mở thanh bar, khi còn một luồng.
        let screen = data.state.screen_subpixels.unwrap_or(crate::domain::font_settings::Subpixels::Unknown);
        data.state.text_settings = Some(session::apply_text_settings(screen, true, normal));
    } else {
        // init_winit tự đặt WAYLAND_DISPLAY sau khi đã kết nối tới desktop bên ngoài.
        crate::backend::winit::init_winit(event_loop, data)?;
    }
    eprintln!("Compositor chạy trên WAYLAND_DISPLAY={}", data.state.socket_name.to_string_lossy());
    Ok(())
}

/// Phần của một phiên thật (không phải màn hình đăng nhập) mở trước thanh bar: Night Light, Xwayland
/// (chạy khi có app X11), báo phiên mới cho các dịch vụ dbus/systemd (trên phần cứng), dịch vụ khay
/// ứng dụng.
#[cfg(target_os = "linux")]
fn start_session(state: &mut Comp, hardware: bool) {
    state.night_start();
    crate::services::xwayland::start(state);
    if hardware {
        update_activation_environment(state);
    }
    // Dịch vụ khay ứng dụng: giữ tên trước khi mở thanh bar, sống suốt phiên (bar mở lại thì app không
    // mất biểu tượng). Sau mọi lần đặt biến môi trường ở trên: zbus chạy thêm luồng.
    crate::services::tray_watcher::start();
}

/// Cho các dịch vụ dbus/systemd (portal, thông báo…) biết phiên Wayland mới.
#[cfg(target_os = "linux")]
fn update_activation_environment(state: &mut Comp) {
    let Some(bin) = platform::path::find_in_path("dbus-update-activation-environment") else { return };
    // XDG_CONFIG_DIRS (có ~/.config/kdedefaults) và QT_QPA_PLATFORMTHEME: cổng KDE và app mở qua
    // D-Bus thấy đúng giao diện KDE đang chọn (bộ màu tối, biểu tượng). FREETYPE_PROPERTIES: chữ
    // của app mở qua D-Bus cũng được làm dày nét. Biến chưa đặt thì bỏ qua.
    let vars = [
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "XDG_SESSION_DESKTOP",
        "XDG_CONFIG_DIRS",
        "QT_QPA_PLATFORMTHEME",
        crate::domain::font_settings::FREETYPE_ENV,
        ipc::ENV,
    ];
    let args: Vec<&str> = std::iter::once("--systemd").chain(vars).collect();
    session::spawn(&mut *state.launcher, &bin, &args);
}

/// Mỗi giây: xem thanh bar (sập thì mở lại), Xwayland, dọn chương trình con đã thoát.
#[cfg(target_os = "linux")]
fn every_second(handle: &LoopHandle<'static, LoopData>, mut bar: Option<crate::services::process::Bar>) {
    let every = std::time::Duration::from_secs(1);
    let timer = handle.insert_source(Timer::from_duration(every), move |_, _, data| {
        if let Some(bar) = &mut bar {
            bar.tick(std::time::Instant::now());
        }
        data.state.xwayland_check();
        data.state.launcher.reap();
        TimeoutAction::ToDuration(every)
    });
    if timer.is_err() {
        eprintln!("Không hẹn được giờ theo dõi thanh bar.");
    }
}

/// App tự khởi động mở sau khi thanh bar vẽ khung đầu tiên (`handle_layer_commit`), để không giành
/// đĩa với nó; thanh bar không lên thì chờ tối đa AUTOSTART_WAIT.
#[cfg(target_os = "linux")]
fn schedule_autostart(handle: &LoopHandle<'static, LoopData>, state: &mut Comp, has_bar: bool) {
    state.pending_autostart = Some(session::autostart);
    if !has_bar {
        state.run_pending_autostart("Không có thanh bar");
        return;
    }
    let timer = handle.insert_source(Timer::from_duration(AUTOSTART_WAIT), |_, _, data| {
        data.state.run_pending_autostart("Thanh bar chưa hiện");
        TimeoutAction::Drop
    });
    if timer.is_err() {
        state.run_pending_autostart("Không hẹn được giờ chờ thanh bar");
    }
}

/// Tự khoá khi không dùng máy: mỗi 15 giây xem đã đủ lâu chưa (`Comp::idle_tick`).
#[cfg(target_os = "linux")]
fn schedule_idle_lock(handle: &LoopHandle<'static, LoopData>) {
    let every = std::time::Duration::from_secs(15);
    let timer = handle.insert_source(Timer::from_duration(every), move |_, _, data| {
        data.state.idle_tick();
        TimeoutAction::ToDuration(every)
    });
    if timer.is_err() {
        eprintln!("Không hẹn được giờ tự khoá màn hình.");
    }
}

/// Màn hình đăng nhập: mở chương trình đăng nhập `path`. Nó thoát (đã đăng nhập xong, hoặc lỗi) thì
/// compositor thoát theo, cùng mã thoát: greetd chờ nó thoát rồi mới mở phiên của người dùng. Trả về
/// chỗ ghi mã thoát của nó.
#[cfg(target_os = "linux")]
fn watch_greeter(handle: &LoopHandle<'static, LoopData>, path: &Path) -> Result<std::rc::Rc<std::cell::Cell<Option<i32>>>, Error> {
    let mut child = crate::services::process::Greeter::start(path)?;
    let exit = std::rc::Rc::new(std::cell::Cell::new(None::<i32>));
    let exited = exit.clone();
    let every = std::time::Duration::from_millis(100);
    handle
        .insert_source(Timer::from_duration(every), move |_, _, data| match child.exited() {
            Some(code) => {
                exited.set(Some(code));
                data.state.loop_signal.stop();
                TimeoutAction::Drop
            }
            None => TimeoutAction::ToDuration(every),
        })
        .map_err(|e| e.error)?;
    Ok(exit)
}

/// Mã thoát của compositor ở màn hình đăng nhập: mã của chương trình đăng nhập. Compositor dừng vì lý
/// do khác (mất màn hình, lỗi…) trước khi nó thoát thì báo lỗi, để greeter-session chuyển sang màn
/// đăng nhập chữ.
#[cfg(target_os = "linux")]
fn greeter_exit_code(exited: Option<i32>) -> i32 {
    match exited {
        Some(code) => {
            eprintln!("Màn hình đăng nhập đã thoát (mã {code}).");
            code
        }
        None => {
            eprintln!("Compositor dừng trước khi màn hình đăng nhập thoát.");
            1
        }
    }
}
