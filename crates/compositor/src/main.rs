//! Compositor Wayland của distro, tự viết trên Smithay (khung lấy từ ví dụ smallvil của Smithay).
//!
//! - Chạy lồng trong một cửa sổ (backend winit) trên một desktop Linux có sẵn, để phát triển.
//! - Hai desktop xếp cửa sổ bằng crate `layout`: Desktop 1 mỗi cửa sổ toàn màn hình (tab),
//!   Desktop 2 tự chia ô.
//! - Hỗ trợ layer-shell: thanh bar (crate `bar`) giữ riêng một dải trên cùng, cửa sổ xếp vào
//!   phần còn lại. Bar nhận danh sách cửa sổ và gửi lệnh qua IPC (crate `ipc`).
//!
//! Chạy trên Linux:
//!
//! ```sh
//! cargo build -p bar && cargo run -p compositor   # compositor tự mở bar nằm cạnh nó
//! cargo run -p compositor -- --mod super          # dùng phím Super thay cho Alt
//! cargo run -p compositor -- --no-bar -c foot     # không mở bar, mở sẵn foot
//! ```

mod desks;
mod handlers;
mod input;
mod ipc_server;
mod state;
mod winit;

#[cfg(target_os = "linux")]
pub struct LoopData {
    pub state: state::Comp,
    pub display_handle: smithay::reexports::wayland_server::DisplayHandle,
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::PathBuf;

    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

    if let Ok(filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    let mut mod_key = state::Mod::Alt;
    let mut command = None;
    let mut bar: Option<PathBuf> =
        std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("bar"))).filter(|p| p.exists());
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--mod" => match args.next().as_deref() {
                Some("super") => mod_key = state::Mod::Super,
                Some("alt") => mod_key = state::Mod::Alt,
                other => return Err(format!("--mod cần 'alt' hoặc 'super', nhận được {other:?}").into()),
            },
            "-c" | "--command" => command = args.next(),
            "--bar" => bar = args.next().map(PathBuf::from),
            "--no-bar" => bar = None,
            other => return Err(format!("Không hiểu tham số: {other}").into()),
        }
    }

    let mut event_loop: EventLoop<'static, LoopData> = EventLoop::try_new()?;
    let display: Display<state::Comp> = Display::new()?;
    let display_handle = display.handle();
    let mut state = state::Comp::new(&mut event_loop, display, mod_key);

    let ipc_path = ipc_server::init(&mut event_loop, &mut state)?;
    // An toàn: lúc này chương trình mới chạy một luồng. Mọi app mở từ đây đều thấy socket IPC.
    unsafe { std::env::set_var(ipc::ENV, &ipc_path) };

    let mut data = LoopData { state, display_handle };
    winit::init_winit(&mut event_loop, &mut data)?;

    match &bar {
        Some(path) => {
            if let Err(e) = std::process::Command::new(path).spawn() {
                eprintln!("Không mở được thanh bar {}: {e}", path.display());
            }
        }
        None => eprintln!("Không mở thanh bar (không tìm thấy file `bar` cạnh compositor, hoặc có --no-bar)."),
    }
    if let Some(cmd) = command {
        std::process::Command::new(cmd).spawn().ok();
    }

    event_loop.run(None, &mut data, |_| {})?;
    let _ = std::fs::remove_file(&ipc_path);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("compositor chỉ chạy trên Linux (Smithay cần Linux).");
    eprintln!("Trên máy này dùng `cargo run -p shell` để xem bản xem trước giao diện.");
    std::process::exit(1);
}
