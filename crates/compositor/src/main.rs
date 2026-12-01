//! Compositor Wayland của distro, tự viết trên Smithay.
//!
//! - Hai backend: chạy lồng trong một cửa sổ (winit, để phát triển) hoặc chạy thẳng trên phần
//!   cứng (udev: DRM/KMS, libinput, libseat) như một desktop thật.
//! - Ba desktop xếp cửa sổ bằng crate `layout`: Desktop 1 mỗi cửa sổ toàn màn hình (tab),
//!   Desktop 2 tự chia ô, kéo khe để đổi tỉ lệ, Desktop 3 cửa sổ tự do kéo thả chồng lên nhau.
//! - Layer-shell cho thanh bar (crate `bar`), IPC cho bar (crate `ipc`), menu của app,
//!   gõ tiếng Việt qua input-method (fcitx5), app X11 qua xwayland-satellite.
//! - Màn hình tỉ lệ cao (HiDPI, cả tỉ lệ lẻ), khoá màn hình (crate `lock`, giao thức
//!   ext-session-lock) và tự khoá khi không dùng máy. Cấu hình ở `~/.config/linux-distro/config`.
//!
//! ```sh
//! linux-distro                      # đang ở trong một desktop khác: chạy lồng; ở TTY: chạy thật
//! linux-distro --backend udev       # ép chạy trên phần cứng (thường do linux-distro-session gọi)
//! linux-distro --backend winit      # ép chạy lồng
//! linux-distro --mod alt|super      # phím chính cho phím tắt
//! linux-distro --no-bar -c foot     # không mở thanh bar, mở sẵn foot
//! ```

mod activation;
mod apps;
mod children;
mod config;
mod cursor;
mod decor;
mod desks;
mod fonts;
mod grabs;
mod handlers;
mod input;
mod ipc_server;
mod lock;
mod media;
mod output;
mod render;
mod screenshot;
mod stats;
mod state;
mod titlebar;
mod udev;
mod winit;

#[cfg(target_os = "linux")]
pub struct LoopData {
    pub state: state::Comp,
    pub display_handle: smithay::reexports::wayland_server::DisplayHandle,
}

#[cfg(target_os = "linux")]
fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

#[cfg(target_os = "linux")]
fn spawn(cmd: &std::path::Path, args: &[&str]) {
    if let Err(e) = children::spawn(std::process::Command::new(cmd).args(args)) {
        eprintln!("Không chạy được {}: {e}", cmd.display());
    }
}

/// App X11 chạy qua xwayland-satellite (nếu máy có cài), trên một số DISPLAY còn trống.
#[cfg(target_os = "linux")]
/// Cỡ bộ đệm gửi tối đa cho mỗi app (xem chỗ tạo `Display`).
#[cfg(target_os = "linux")]
const CLIENT_BUFFER_MAX: usize = 4 * 1024 * 1024;

#[cfg(target_os = "linux")]
fn start_xwayland_satellite() {
    let Some(bin) = find_in_path("xwayland-satellite") else {
        // Không để app X11 lọt sang X server của desktop bên ngoài (khi chạy lồng).
        unsafe { std::env::remove_var("DISPLAY") };
        eprintln!("Không có xwayland-satellite: app X11 sẽ không chạy được.");
        return;
    };
    let free = |n: &u32| {
        !std::path::Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
            && !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists()
    };
    let n = (1..64).find(free).unwrap_or(1);
    let display = format!(":{n}");
    match children::spawn(std::process::Command::new(&bin).arg(&display)) {
        // An toàn: chương trình vẫn chỉ có một luồng.
        Ok(_) => unsafe { std::env::set_var("DISPLAY", &display) },
        Err(e) => eprintln!("Không chạy được xwayland-satellite: {e}"),
    }
}

/// App tự khởi động khi vào phiên:
///
/// - theo chuẩn freedesktop (`~/.config/autostart`, `/etc/xdg/autostart`), bỏ mục dành riêng cho
///   desktop khác (`OnlyShowIn=KDE`…), ví dụ khay cập nhật của CachyOS, KDE Connect;
/// - bộ gõ fcitx5 (trừ khi người dùng tắt mục tự khởi động của nó): compositor tự mở, và nếu một
///   phiên khác của cùng người dùng đang giữ fcitx5 (Plasma ở VT khác) thì bảo bản đó thoát trước;
/// - trình hiện thông báo mako, nếu máy có (xem `start_notifications`);
/// - thiết lập chữ của KDE cho app GTK, Chromium, Electron, X11 (fonts.rs);
/// - các lệnh trong `~/.config/linux-distro/autostart`, mỗi dòng một lệnh.
#[cfg(target_os = "linux")]
fn autostart() {
    let sh = std::path::Path::new("sh");
    let mut want_fcitx = find_in_path("fcitx5").is_some();
    for (name, entry) in apps::collect(&apps::autostart_dirs()) {
        let run = entry.should_run(apps::DESKTOP, apps::program_exists);
        if entry.program() == "fcitx5" {
            want_fcitx &= run;
        } else if run {
            eprintln!("Tự khởi động: {name}");
            spawn(sh, &["-c", &entry.command()]);
        }
    }
    if want_fcitx {
        spawn(sh, &["-c", "fcitx5-remote -e >/dev/null 2>&1; sleep 0.5; exec fcitx5 -d -r"]);
    }
    start_notifications();
    // Chữ của app GTK, Chromium, Electron, X11 vẽ như bên KDE (khử răng cưa điểm con…).
    fonts::sync_from_kde(|cmd| spawn(sh, &["-c", cmd]));
    let text = config::dir().and_then(|d| std::fs::read_to_string(d.join("autostart")).ok());
    for line in text.iter().flat_map(|t| t.lines()).map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        spawn(sh, &["-c", line]);
    }
}

/// Cấu hình mako kèm theo distro (packaging/mako.conf), dùng khi người dùng chưa có cấu hình riêng.
#[cfg(target_os = "linux")]
const MAKO_CONFIG: &str = "/usr/share/linux-distro/mako.conf";

/// Mở trình hiện thông báo mako (nếu máy có). Thiếu trình hiện thông báo, app hiện thông báo qua
/// D-Bus (Slack khi có tin nhắn mới…) phải chờ 25 giây rồi mới bỏ cuộc, vì file dịch vụ của Plasma
/// chờ plasmashell, mà ngoài Plasma thì không có plasmashell; trong lúc chờ app đứng hình.
#[cfg(target_os = "linux")]
fn start_notifications() {
    if find_in_path("mako").is_none() {
        eprintln!("Không có mako: app hiện thông báo sẽ bị treo 25 giây mỗi lần (cài: sudo pacman -S mako).");
        return;
    }
    let own = config::dir().and_then(|d| d.parent().map(|c| c.join("mako/config"))).is_some_and(|p| p.is_file());
    let mut args: Vec<&str> = Vec::new();
    if !own && std::path::Path::new(MAKO_CONFIG).is_file() {
        args.extend(["--config", MAKO_CONFIG]);
    }
    spawn(std::path::Path::new("mako"), &args);
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::PathBuf;
    // `linux-distro --stats …`: hỏi số liệu hiệu năng của phiên đang chạy rồi thoát (stats.rs).
    if std::env::args().nth(1).as_deref() == Some("--stats") {
        let rest: Vec<String> = std::env::args().skip(2).collect();
        return stats::cli(&rest);
    }

    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

    if let Ok(filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    let mut hardware = !nested;
    let mut mod_key = None;
    let mut command = None;
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    // Chương trình đi kèm: cạnh file chạy này (bản cài), trong PATH, hoặc tên lúc dựng (cargo).
    let companion = |installed: &str, dev: &str| -> Option<PathBuf> {
        exe_dir
            .as_ref()
            .map(|d| d.join(installed))
            .filter(|p| p.is_file())
            .or_else(|| find_in_path(installed))
            .or_else(|| exe_dir.as_ref().map(|d| d.join(dev)).filter(|p| p.is_file()))
    };
    let mut bar = companion("linux-distro-bar", "bar");
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--backend" => match args.next().as_deref() {
                Some("udev") => hardware = true,
                Some("winit") => hardware = false,
                other => return Err(format!("--backend cần 'udev' hoặc 'winit', nhận được {other:?}").into()),
            },
            "--mod" => match args.next().as_deref() {
                Some("super") => mod_key = Some(state::Mod::Super),
                Some("alt") => mod_key = Some(state::Mod::Alt),
                other => return Err(format!("--mod cần 'alt' hoặc 'super', nhận được {other:?}").into()),
            },
            "-c" | "--command" => command = args.next(),
            "--bar" => bar = args.next().map(PathBuf::from),
            "--no-bar" => bar = None,
            other => return Err(format!("Không hiểu tham số: {other}").into()),
        }
    }
    // Chạy lồng thì desktop bên ngoài giữ phím Super, nên mặc định dùng Alt.
    let mod_key = mod_key.unwrap_or(if hardware { state::Mod::Super } else { state::Mod::Alt });

    let config = config::Config::load();
    let lock_command = match &config.lock_command {
        Some(cmd) => Some(lock::LockCommand::Shell(cmd.clone())),
        None => companion("linux-distro-lock", "lock").map(lock::LockCommand::Program),
    };
    let lock_after = config.lock_after_secs;

    let mut event_loop: EventLoop<'static, LoopData> = EventLoop::try_new()?;
    let display: Display<state::Comp> = Display::new()?;
    // Bộ đệm gửi cho mỗi app tối đa 4 MB (mặc định 4 KB). App đứng hình vài giây (Slack chờ D-Bus 25
    // giây khi hiện thông báo…) trong lúc chuột di qua là đầy 4 KB, và thư viện Wayland ngắt kết nối
    // của app: cửa sổ biến mất. Bộ đệm chỉ lớn lên khi app chậm đọc.
    display.handle().set_default_max_buffer_size(CLIENT_BUFFER_MAX);
    let display_handle = display.handle();
    let mut state = state::Comp::new(&mut event_loop, display, mod_key, config, lock_command);

    let ipc_path = ipc_server::init(&mut event_loop, &mut state)?;
    // An toàn: lúc này chương trình mới chạy một luồng. Mọi app mở từ đây đều thấy các biến này.
    unsafe { std::env::set_var(ipc::ENV, &ipc_path) };

    let mut data = LoopData { state, display_handle };
    if hardware {
        udev::init_udev(&mut event_loop, &mut data)?;
        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", &data.state.socket_name);
            if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
                std::env::set_var("XDG_CURRENT_DESKTOP", "linux-distro");
            }
        }
    } else {
        // init_winit tự đặt WAYLAND_DISPLAY sau khi đã kết nối tới desktop bên ngoài.
        winit::init_winit(&mut event_loop, &mut data)?;
    }
    eprintln!("Compositor chạy trên WAYLAND_DISPLAY={}", data.state.socket_name.to_string_lossy());

    start_xwayland_satellite();
    if hardware {
        // Cho các dịch vụ dbus/systemd (portal, thông báo…) biết phiên Wayland mới.
        if let Some(bin) = find_in_path("dbus-update-activation-environment") {
            spawn(&bin, &["--systemd", "WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", ipc::ENV]);
        }
    }

    // Thanh bar sập thì tự mở lại; chương trình con nào thoát thì dọn (xem children.rs).
    let mut bar = bar.map(children::Bar::start);
    if bar.is_none() {
        eprintln!("Không mở thanh bar (không tìm thấy linux-distro-bar, hoặc có --no-bar).");
    }
    {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let every = std::time::Duration::from_secs(1);
        let timer = event_loop.handle().insert_source(Timer::from_duration(every), move |_, _, _| {
            if let Some(bar) = &mut bar {
                bar.tick(std::time::Instant::now());
            }
            children::reap();
            TimeoutAction::ToDuration(every)
        });
        if timer.is_err() {
            eprintln!("Không hẹn được giờ theo dõi thanh bar.");
        }
    }
    if hardware {
        // Dịch vụ D-Bus cho Spectacle (chụp màn hình). Mở sau mọi lần đặt biến môi trường ở trên:
        // zbus chạy thêm luồng, mà đặt biến môi trường chỉ an toàn khi còn một luồng.
        screenshot::start(&event_loop.handle());
        autostart();
        // Tự khoá khi không dùng máy (chạy lồng thì để desktop bên ngoài lo việc này).
        if lock_after > 0 {
            use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
            let every = std::time::Duration::from_secs(15);
            let timer = event_loop.handle().insert_source(Timer::from_duration(every), move |_, _, data| {
                data.state.idle_tick();
                TimeoutAction::ToDuration(every)
            });
            if timer.is_err() {
                eprintln!("Không hẹn được giờ tự khoá màn hình.");
            }
        }
    }
    if let Some(cmd) = command {
        spawn(std::path::Path::new("sh"), &["-c", &cmd]);
    }

    event_loop.run(None, &mut data, |data| {
        data.state.space.refresh();
        data.state.popups.cleanup();
        let _ = data.display_handle.flush_clients();
    })?;
    let _ = std::fs::remove_file(&ipc_path);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, path, rest @ ..] = args.as_slice() {
        if flag == "--preview-titlebar" {
            let scale = rest.first().and_then(|s| s.parse().ok()).unwrap_or(1.0);
            preview_titlebar(path, scale);
            return;
        }
    }
    eprintln!("compositor chỉ chạy trên Linux (Smithay cần Linux).");
    eprintln!("Trên máy này dùng `cargo run -p shell` để xem bản xem trước giao diện.");
    std::process::exit(1);
}

/// Ảnh xem trước các trạng thái của thanh tiêu đề, xếp chồng (chỉ để xem trên máy phát triển).
#[cfg(not(target_os = "linux"))]
fn preview_titlebar(path: &str, scale: f32) {
    use titlebar::{Button, Spec};
    let mut fonts = titlebar::Fonts::load();
    let spec = |title: &str, focused, maximized, hover| Spec {
        title: title.into(),
        width: 640,
        focused,
        maximized,
        hover,
        pressed: None,
    };
    let rows = [
        spec("~/dev/linux_distro — foot", true, false, None),
        spec("~/dev/linux_distro — foot", true, false, Some(Button::Close)),
        spec("Cài đặt hệ thống", true, true, Some(Button::Maximize)),
        spec("Một tiêu đề rất dài để xem thanh tiêu đề cắt bớt chữ thế nào khi không đủ chỗ", false, false, None),
    ];
    let gap = (8.0 * scale).round() as u32;
    let canvases: Vec<textrender::Canvas> = rows.iter().map(|s| titlebar::draw(fonts.as_mut(), s, scale)).collect();
    let width = canvases[0].width + 2 * gap;
    let height = canvases.iter().map(|c| c.height + gap).sum::<u32>() + gap;
    let mut out = textrender::Canvas::new(width, height, [0x1b, 0x1c, 0x1b]);
    let mut y = gap;
    for c in &canvases {
        out.blit(c, gap as i32, y as i32);
        y += c.height + gap;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, out.width, out.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&out.pixels)).expect("ghi PNG");
    println!("{path}");
}
