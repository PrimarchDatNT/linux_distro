//! Theo dõi hiệu năng khung hình của TRE (`tre-perf`): biểu đồ khoảng cách giữa các khung (lỡ nhịp tô
//! đỏ), thời gian CPU dựng cảnh và lúc màn hình hiện, số khung mỗi giây, và app nào vẽ lúc nào,
//! thẳng hàng theo thời gian. Rê chuột lên biểu đồ để xem từng khung; tạm dừng để soi một lần giật;
//! lưu ra tệp JSON. Số liệu lấy từ compositor qua socket IPC (lệnh `trace`, xem `domain::stats`
//! của compositor), hỏi 4 lần mỗi giây.
//!
//! ```sh
//! tre-perf                      # mở cửa sổ (trong phiên TRE)
//! tre-perf --record out.png|out.json [--seconds 2] [--span 10|30] [--screen N]
//!                               # không mở cửa sổ: lấy số liệu của phiên đang chạy rồi vẽ ra PNG / lưu JSON
//! tre-perf --preview anh.png [--width 1100] [--height 720] [--scale 1.5] [--span 10|30]
//!          [--hover X,Y] [--paused] [--screen N]      # vẽ bằng dữ liệu giả ra PNG, chạy cả trên macOS
//! ```

mod demo;
mod draw;
mod model;

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod poll;

struct Preview {
    path: String,
    /// `--screen` có được đưa vào không (không thì `--record` chọn màn hình vẽ nhiều nhất).
    screen_set: bool,
    width: u32,
    height: u32,
    scale: f32,
    span: f64,
    hover: Option<(f32, f32)>,
    paused: bool,
    screen: u8,
}

fn preview(o: &Preview) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let timeline = demo::timeline();
    let view = draw::View {
        timeline: &timeline,
        output: o.screen,
        span: o.span,
        end: demo::END,
        paused: o.paused,
        connected: true,
        pointer: o.hover,
        notice: o.paused.then_some("Saved ~/.local/state/tre/perf/trace-20261202-180000.json"),
    };
    let drawn = draw::draw(&mut fonts, &view, o.width, o.height, o.scale);
    ui_kit::png::save(&o.path, &drawn.canvas);
    println!("{}", o.path);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (w, h) = draw::DEFAULT_SIZE;
    let mut o = Preview { path: String::new(), screen_set: false, width: w, height: h, scale: 1.0, span: 10.0, hover: None, paused: false, screen: 0 };
    let mut preview_path = None;
    let mut record_path = None;
    let mut seconds = 2.0;
    let number = |v: Option<String>, name: &str| -> f32 {
        v.and_then(|v| v.parse().ok()).unwrap_or_else(|| {
            eprintln!("{name} cần một số");
            std::process::exit(2);
        })
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--preview" => preview_path = args.next(),
            "--record" => record_path = args.next(),
            "--seconds" => seconds = number(args.next(), "--seconds") as f64,
            "--width" => o.width = number(args.next(), "--width") as u32,
            "--height" => o.height = number(args.next(), "--height") as u32,
            "--scale" => o.scale = number(args.next(), "--scale"),
            "--span" => o.span = number(args.next(), "--span") as f64,
            "--screen" => {
                o.screen = number(args.next(), "--screen") as u8;
                o.screen_set = true;
            }
            "--paused" => o.paused = true,
            "--hover" => {
                let v = args.next().unwrap_or_default();
                let xy: Vec<f32> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if xy.len() != 2 {
                    eprintln!("--hover cần X,Y (pixel logic), ví dụ 700,200");
                    std::process::exit(2);
                }
                o.hover = Some((xy[0], xy[1]));
            }
            "-h" | "--help" => {
                println!(
                    "tre-perf: theo dõi hiệu năng khung hình của TRE.\n  tre-perf\n  tre-perf --record out.png|out.json [--seconds N] [--span 10|30] [--screen N]\n  tre-perf --preview anh.png [--width N] [--height N] [--scale N] [--span 10|30] [--hover X,Y] [--paused] [--screen N]"
                );
                return;
            }
            other => {
                eprintln!("Không hiểu tham số: {other}");
                std::process::exit(2);
            }
        }
    }
    if let Some(path) = preview_path {
        o.path = path;
        preview(&o);
        return;
    }
    if let Some(path) = record_path {
        o.path = path;
        record(&o, seconds);
        return;
    }
    run();
}

/// `--record`: hỏi compositor trong `seconds` giây (lần hỏi đầu đã có ~30 giây gần nhất), rồi vẽ ra PNG
/// hoặc lưu JSON (cùng định dạng với nút Save).
#[cfg(target_os = "linux")]
fn record(o: &Preview, seconds: f64) {
    ui_kit::palette::load_accent();
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let (tx, rx) = std::sync::mpsc::channel();
    poll::spawn(move |m| tx.send(m).is_ok(), Arc::new(AtomicBool::new(false)));
    let mut timeline = model::Timeline::default();
    let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.3));
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(poll::Msg::Connected) => timeline.clear(),
            Ok(poll::Msg::Trace(t)) => timeline.apply(t),
            Ok(poll::Msg::Lost(why)) => {
                eprintln!("{why}");
                std::process::exit(1);
            }
            Err(_) => break,
        }
    }
    if o.path.ends_with(".png") {
        let Some(mut fonts) = draw::Fonts::load() else {
            eprintln!("Không tìm thấy font để vẽ.");
            std::process::exit(1);
        };
        let output = if o.screen_set { o.screen } else { timeline.busiest_output(o.span) };
        let view = draw::View { timeline: &timeline, output, span: o.span, end: timeline.now, paused: false, connected: true, pointer: None, notice: None };
        let drawn = draw::draw(&mut fonts, &view, o.width, o.height, o.scale);
        ui_kit::png::save(&o.path, &drawn.canvas);
    } else if let Err(e) = std::fs::write(&o.path, ipc::encode(&timeline.to_trace())) {
        eprintln!("Không ghi được {}: {e}", o.path);
        std::process::exit(1);
    }
    println!("{}", o.path);
}

#[cfg(not(target_os = "linux"))]
fn record(_: &Preview, _: f64) {
    eprintln!("--record chỉ chạy trong phiên TRE (Linux).");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn run() {
    if let Err(e) = app::run() {
        eprintln!("tre-perf dừng vì lỗi: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn run() {
    eprintln!("tre-perf chỉ chạy thật trong phiên TRE (Linux). Trên máy này dùng: tre-perf --preview anh.png");
    std::process::exit(1);
}
