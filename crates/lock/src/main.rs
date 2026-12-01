//! Màn hình khoá của distro (`linux-distro-lock`).
//!
//! Chạy được trên mọi compositor có giao thức ext-session-lock (compositor của distro, sway,
//! Hyprland, niri…). Kiểm tra mật khẩu qua PAM, tự vẽ bằng CPU với `textrender`, đúng tỉ lệ của
//! từng màn hình.
//!
//! ```sh
//! lock                     # khoá ngay (compositor tự gọi khi bấm Super+L hoặc hết giờ chờ)
//! lock --check             # thử mật khẩu trong terminal, không khoá gì (chỉ trên Linux)
//! lock --preview khoa.png [--width 1440] [--height 900] [--scale 2] [--state idle|typing|checking|wrong]
//! ```

#[cfg(target_os = "linux")]
mod app;
mod check;
mod draw;
#[cfg(target_os = "linux")]
mod pam;
mod user;

fn preview(path: &str, width: u32, height: u32, scale: f32, state: &str) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let (status, typed) = match state {
        "idle" => (draw::Status::Idle, 0),
        "typing" => (draw::Status::Typing, 9),
        "checking" => (draw::Status::Checking, 9),
        "wrong" => (draw::Status::Wrong { attempts: 2, message: "Wrong password".into() }, 0),
        other => {
            eprintln!("--state cần idle, typing, checking hoặc wrong, nhận được {other}");
            std::process::exit(2);
        }
    };
    let (_, user) = user::current_user();
    let view = draw::View {
        time: &platform::time::clock(),
        date: &platform::time::today(),
        user: &user,
        typed,
        status: &status,
        caps_lock: state == "wrong",
    };
    let canvas = draw::draw(&mut fonts, &view, width, height, scale);
    ui_kit::png::save(path, &canvas);
    println!("{path}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut preview_path = None;
    let mut check = false;
    let (mut width, mut height, mut scale) = (1440u32, 900u32, 1.0f32);
    let mut state = String::from("typing");
    let number = |v: Option<String>, name: &str| -> f32 {
        v.and_then(|v| v.parse().ok()).unwrap_or_else(|| {
            eprintln!("{name} cần một số");
            std::process::exit(2);
        })
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--preview" => preview_path = args.next(),
            "--width" => width = number(args.next(), "--width") as u32,
            "--height" => height = number(args.next(), "--height") as u32,
            "--scale" => scale = number(args.next(), "--scale"),
            "--state" => state = args.next().unwrap_or_default(),
            "--check" => check = true,
            other => {
                eprintln!("Không hiểu tham số: {other}");
                std::process::exit(2);
            }
        }
    }
    if let Some(path) = preview_path {
        preview(&path, width, height, scale, &state);
        return;
    }
    if check {
        check::check_password();
        return;
    }
    run();
}

#[cfg(target_os = "linux")]
fn run() {
    if let Err(e) = app::run() {
        eprintln!("Màn khoá dừng vì lỗi: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn run() {
    eprintln!("Màn khoá chỉ chạy thật trên Linux (Wayland). Trên máy này dùng: lock --preview khoa.png");
    std::process::exit(1);
}
