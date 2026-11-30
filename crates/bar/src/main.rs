//! Thanh bar của distro.
//!
//! Trên Linux, bar chạy dạng layer-shell trên compositor: giữ 34 px trên cùng màn hình, nhận danh
//! sách cửa sổ qua IPC (crate `ipc`) và gửi lệnh khi bấm. Bar tự vẽ bằng CPU với `textrender`
//! (kiểu chữ mặc định của distro), không cần GPU.
//!
//! ```sh
//! bar                              # chạy thật (compositor thường tự mở bar)
//! bar --preview bar.png [--width 1280] [--scale 2] [--desk 3]   # xuất ảnh xem trước, chạy cả trên macOS
//! ```

mod app;
mod draw;

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn preview(path: &str, width: u32, scale: f32, desk: u8) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut state = draw::sample_state();
    state.desk = desk;
    state.focused = state.current().last().map(|w| w.id);
    let frame = draw::Frame { state: &state, clock: &clock(), hover: Some(draw::Hit::Tab(3)) };
    let (canvas, _) = draw::draw(&mut fonts, &frame, width, scale);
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
    let (mut width, mut scale, mut desk) = (1280u32, 1.0f32, 2u8);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--preview" => preview_path = args.next(),
            "--width" => width = args.next().and_then(|v| v.parse().ok()).expect("--width cần một số"),
            "--scale" => scale = args.next().and_then(|v| v.parse().ok()).expect("--scale cần một số"),
            "--desk" => desk = args.next().and_then(|v| v.parse().ok()).expect("--desk cần 1, 2 hoặc 3"),
            other => {
                eprintln!("Không hiểu tham số: {other}");
                std::process::exit(2);
            }
        }
    }
    if let Some(path) = preview_path {
        preview(&path, width, scale, desk);
        return;
    }
    run();
}

#[cfg(target_os = "linux")]
fn run() {
    if let Err(e) = app::run() {
        eprintln!("bar dừng vì lỗi: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn run() {
    eprintln!("bar chỉ chạy thật trên Linux (Wayland). Trên máy này dùng: bar --preview bar.png");
    std::process::exit(1);
}
