//! Compositor Wayland của distro, tự viết trên Smithay.
//!
//! - Hai backend: chạy lồng trong một cửa sổ (winit, để phát triển) hoặc chạy thẳng trên phần
//!   cứng (udev: DRM/KMS, libinput, libseat) như một desktop thật.
//! - Ba desktop xếp cửa sổ bằng crate `layout`: Desktop 1 mỗi cửa sổ toàn màn hình (tab),
//!   Desktop 2 tự chia ô, kéo khe để đổi tỉ lệ, Desktop 3 cửa sổ tự do kéo thả chồng lên nhau.
//! - Layer-shell cho thanh bar (crate `bar`), IPC cho bar (crate `ipc`), menu của app,
//!   gõ tiếng Việt qua input-method (fcitx5), app X11 qua xwayland-satellite.
//! - Màn hình tỉ lệ cao (HiDPI, cả tỉ lệ lẻ), khoá màn hình (crate `lock`, giao thức
//!   ext-session-lock) và tự khoá khi không dùng máy. Cấu hình ở `~/.config/tre/config`.
//!
//! ```sh
//! tre                      # đang ở trong một desktop khác: chạy lồng; ở TTY: chạy thật
//! tre --backend udev       # ép chạy trên phần cứng (thường do tre-session gọi)
//! tre --backend winit      # ép chạy lồng
//! tre --mod alt|super      # phím chính cho phím tắt
//! tre --no-bar -c foot     # không mở thanh bar, mở sẵn foot
//! tre --stats              # số liệu khung hình của phiên đang chạy
//! tre --output             # màn hình, chế độ hiển thị; đổi: tre --output HDMI-A-1 --mode 3840x2160@30 --scale 2
//! tre --accent             # màu nhấn của theme và bảng màu; đổi: tre --accent 3daee9 (hay tre --accent blue)
//! ```

// Tầng (ai được dùng ai: xem README, mục Cấu trúc):
// - domain: luật thuần và dữ liệu, chạy trên mọi hệ điều hành, có test;
// - ui: vẽ bằng CPU (thanh tiêu đề), mọi hệ điều hành;
// - ports: giao diện giữa `Comp` và bên ngoài (mở chương trình con), có bản giả cho test;
// - state: `Comp` (trạng thái compositor) và hành vi gắn với kiểu của Smithay;
// - render: những gì vẽ lên màn hình, và trait `Backend` (nơi vẽ ra);
// - input: bàn phím, chuột, kéo thả;
// - wayland: các giao thức Wayland (`*Handler` của Smithay);
// - backend: chạy trên phần cứng (udev) hoặc lồng trong cửa sổ (winit);
// - services: chương trình con, IPC cho thanh bar, D-Bus chụp màn hình;
// - app: dựng tất cả lại và chạy (tham số, phiên, `--stats`, `--output`).
mod app;
mod domain;
mod ports;
mod services;
mod ui;
#[cfg(target_os = "linux")]
mod backend;
#[cfg(target_os = "linux")]
mod input;
#[cfg(target_os = "linux")]
mod render;
#[cfg(target_os = "linux")]
mod state;
#[cfg(target_os = "linux")]
mod wayland;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    app::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, path, rest @ ..] = args.as_slice() {
        if flag == "--preview-titlebar" {
            let scale = rest.first().and_then(|s| s.parse().ok()).unwrap_or(1.0);
            app::preview::titlebar(path, scale);
            return;
        }
    }
    eprintln!("compositor chỉ chạy trên Linux (Smithay cần Linux).");
    eprintln!("Trên máy này dùng `bar --preview bar.png` hoặc `compositor --preview-titlebar anh.png` để xem trước giao diện.");
    std::process::exit(1);
}
