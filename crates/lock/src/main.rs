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
mod draw;
#[cfg(target_os = "linux")]
mod pam;

use chrono::{Datelike, Local};

fn clock() -> String {
    Local::now().format("%H:%M").to_string()
}

/// Ví dụ "Monday, November 30" (giao diện DE dùng tiếng Anh).
fn date() -> String {
    let now = Local::now();
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
    ];
    let day = DAYS[now.weekday().num_days_from_monday() as usize];
    format!("{day}, {} {}", MONTHS[now.month0() as usize], now.day())
}

/// Tên đăng nhập (để kiểm tra mật khẩu) và tên hiển thị (họ tên trong /etc/passwd nếu có).
fn current_user() -> (String, String) {
    // An toàn: getpwuid trả về con trỏ tới vùng nhớ tĩnh của libc; chỉ đọc ngay ở đây.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            let login = std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
            let full = if (*pw).pw_gecos.is_null() {
                String::new()
            } else {
                let gecos = std::ffi::CStr::from_ptr((*pw).pw_gecos).to_string_lossy();
                gecos.split(',').next().unwrap_or("").trim().to_string()
            };
            let display = if full.is_empty() { login.clone() } else { full };
            return (login, display);
        }
    }
    let login = std::env::var("USER").unwrap_or_else(|_| "user".into());
    (login.clone(), login)
}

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
    let (_, user) = current_user();
    let view = draw::View {
        time: &clock(),
        date: &date(),
        user: &user,
        typed,
        status: &status,
        caps_lock: state == "wrong",
    };
    let canvas = draw::draw(&mut fonts, &view, width, height, scale);
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, canvas.width, canvas.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&canvas.pixels)).expect("ghi PNG");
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
        check_password();
        return;
    }
    run();
}

/// Đọc một dòng từ terminal mà không hiện chữ đang gõ.
#[cfg(target_os = "linux")]
fn read_hidden_line() -> String {
    use std::io::BufRead;
    // An toàn: termios là struct C thuần, tcgetattr điền đầy đủ trước khi dùng.
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let tty = unsafe { libc::tcgetattr(0, &mut term) } == 0;
    if tty {
        let mut quiet = term;
        quiet.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
    }
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    if tty {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
        eprintln!();
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    line
}

/// `--check`: thử mật khẩu qua đúng đường PAM của màn khoá, để chắc chắn mở được trước khi khoá thật.
#[cfg(target_os = "linux")]
fn check_password() {
    let (login, _) = current_user();
    eprint!("Password for {login} (hidden): ");
    let mut password = read_hidden_line();
    let result = pam::authenticate(&login, &password);
    // An toàn: ghi đè các byte hiện có bằng 0, chuỗi vẫn là UTF-8 hợp lệ.
    pam::wipe(unsafe { password.as_bytes_mut() });
    match result {
        Ok(()) => println!("Correct password: the lock screen will unlock."),
        Err(e) => {
            println!("Could not unlock: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn check_password() {
    eprintln!("--check chỉ chạy trên Linux (cần PAM).");
    std::process::exit(1);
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
