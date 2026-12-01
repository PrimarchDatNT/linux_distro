//! Thanh bar của distro.
//!
//! Trên Linux, bar chạy dạng layer-shell trên compositor: giữ 34 px trên cùng màn hình, nhận danh
//! sách cửa sổ qua IPC (crate `ipc`) và gửi lệnh khi bấm. Bar tự vẽ bằng CPU với `textrender`
//! (kiểu chữ mặc định của distro), không cần GPU.
//!
//! ```sh
//! bar                              # chạy thật (compositor thường tự mở bar)
//! bar --preview bar.png [--width 1280] [--scale 2] [--desk 3]   # xuất ảnh xem trước, chạy cả trên macOS
//! bar --preview-panel bang.png [--page main|wifi|bt|tray] [--scale 2]   # xem trước trung tâm điều khiển
//! bar --preview-osd muc.png [--scale 2]   # xem trước bảng mức âm lượng / độ sáng
//! bar --preview-launcher menu.png [--scale 2]   # xem trước menu ứng dụng
//! ```

mod app;
mod art;
mod backend;
mod desktop;
mod devices;
mod draw;
mod icons;
mod launcher;
mod mpris;
mod mprismodel;
mod osd;
mod panel;
mod system;
mod tray;
mod traymodel;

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
    let sys = system::sample();
    let tray = traymodel::sample_items();
    // Biểu tượng app trên tab: tìm như thanh bar thật (file .desktop của máy, hình app cài, Papirus).
    let mut finder = icons::IconFinder::for_apps();
    let icon_names = desktop::icon_map(&desktop::load_all());
    let px = (draw::TAB_ICON * scale).round() as u32;
    let tab_icons = state.windows.iter().map(|w| (w.app_id.clone(), finder.load_app_icon(&w.app_id, &icon_names, px))).collect();
    let frame = draw::Frame {
        state: &state,
        clock: &clock(),
        hover: Some(draw::Hit::Tab(3)),
        system: &sys,
        panel_open: false,
        tray: &tray,
        names: &desktop::name_map(&desktop::sample_apps()),
        tab_icons: &tab_icons,
    };
    let (canvas, _) = draw::draw(&mut fonts, &frame, width, scale);
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, canvas.width, canvas.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&canvas.pixels)).expect("ghi PNG");
    println!("{path}");
}

/// Ảnh xem trước trung tâm điều khiển với trạng thái mẫu, đặt trên nền tối như trên màn hình.
fn preview_panel(path: &str, scale: f32, page: &str) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut sys = system::sample();
    let mut ui = panel::Ui::default();
    match page {
        "wifi" => {
            ui.page = panel::Page::Wifi;
            ui.password = Some(("TP-Link_5G".into(), 6));
            ui.hover = Some(panel::PanelHit::Network(1));
            sys.busy = Some("Scanning for networks…".into());
        }
        "tray" => {
            ui.page = panel::Page::Tray;
            ui.tray_key = Some(":1.20".into());
            ui.hover = Some(panel::PanelHit::MenuItem(4));
        }
        "bt" => {
            ui.page = panel::Page::Bluetooth;
            ui.hover = Some(panel::PanelHit::Device(1));
            if let Some(bt) = sys.bluetooth.as_mut() {
                bt.scanning = true;
            }
        }
        _ => {
            ui.hover = Some(panel::PanelHit::WifiOpen);
            ui.confirm = Some(panel::Power::PowerOff);
        }
    }
    let today = chrono::Local::now().date_naive();
    let tray = traymodel::sample_items();
    let menu = traymodel::sample_menu();
    let player = mprismodel::sample_player();
    let drawn = panel::draw(&mut fonts, &sys, &tray, Some(&menu), Some(&player), &ui, today, scale);
    let argb = panel::to_argb_rounded(&drawn.canvas, scale);
    let m = (16.0 * scale) as u32;
    let mut out = textrender::Canvas::new(drawn.canvas.width + 2 * m, drawn.canvas.height + 2 * m, [0x1b, 0x1c, 0x1b]);
    blend(&mut out, &argb, drawn.canvas.width, m, m);
    write_png(path, &out);
    println!("{path} ({} pixel logic)", drawn.height);
}

/// Ảnh xem trước các kiểu bảng mức, xếp chồng.
fn preview_osd(path: &str, scale: f32) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let kinds = [
        osd::Osd::Volume { level: 0.45, muted: false },
        osd::Osd::Volume { level: 0.45, muted: true },
        osd::Osd::Brightness { level: 0.8 },
        osd::Osd::Mic { muted: true },
        osd::Osd::Media {
            icon: osd::I_PLAY,
            title: "A very long song title to test truncation (extended mix)".into(),
            subtitle: "Some Artist · Spotify".into(),
        },
        osd::Osd::Media { icon: osd::I_NEXT, title: "mpv".into(), subtitle: String::new() },
        osd::Osd::no_player(),
        osd::Osd::no_backlight(),
    ];
    let m = (16.0 * scale) as u32;
    let (w, h) = ((osd::WIDTH * scale).round() as u32, (osd::HEIGHT * scale).round() as u32);
    let mut out = textrender::Canvas::new(w + 2 * m, (h + m) * kinds.len() as u32 + m, [0x1b, 0x1c, 0x1b]);
    for (i, kind) in kinds.iter().enumerate() {
        let canvas = osd::draw(&mut fonts, kind, scale);
        let argb = panel::to_argb_rounded_r(&canvas, scale, osd::RADIUS);
        blend(&mut out, &argb, canvas.width, m, m + i as u32 * (h + m));
    }
    write_png(path, &out);
    println!("{path}");
}

/// Ảnh xem trước menu ứng dụng: chưa gõ gì (app hay mở trước), và đang tìm "trinh".
fn preview_launcher(path: &str, scale: f32) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut apps = desktop::sample_apps();
    apps.sort_by_key(|a| desktop::fold(&a.name));
    let counts = std::collections::HashMap::from([("org.kde.konsole.desktop".to_string(), 9), ("firefox.desktop".to_string(), 4)]);
    // Một biểu tượng mẫu (dải màu) cho Konsole, các app khác hiện chữ cái đầu.
    let size = 64u32;
    let rgba = (0..size * size).flat_map(|i| [0x41, 0xc7 - (i / size) as u8, 0x7c, 255]).collect();
    let icons = std::collections::HashMap::from([("utilities-terminal".to_string(), Some(traymodel::Icon { w: size, h: size, rgba }))]);
    let mut states = Vec::new();
    let mut l = launcher::Launcher::default();
    l.refresh(&apps, &counts);
    l.hover = Some(2);
    states.push(l);
    let mut l = launcher::Launcher { query: "trinh".into(), ..Default::default() };
    l.refresh(&apps, &counts);
    l.move_by(1);
    states.push(l);
    let m = (16.0 * scale) as u32;
    let (w, h) = ((launcher::WIDTH * scale).round() as u32, (launcher::HEIGHT * scale).round() as u32);
    let mut out = textrender::Canvas::new(w + 2 * m, (h + m) * states.len() as u32 + m, [0x1b, 0x1c, 0x1b]);
    for (i, l) in states.iter().enumerate() {
        let canvas = launcher::draw(&mut fonts, &apps, l, &icons, scale);
        let argb = panel::to_argb_rounded_r(&canvas, scale, launcher::RADIUS);
        blend(&mut out, &argb, canvas.width, m, m + i as u32 * (h + m));
    }
    write_png(path, &out);
    println!("{path}");
}

/// Đặt ảnh ARGB (đã nhân alpha, thứ tự byte B G R A) rộng `w` lên `out` tại (x0, y0).
fn blend(out: &mut textrender::Canvas, argb: &[u8], w: u32, x0: u32, y0: u32) {
    for (i, px) in argb.chunks_exact(4).enumerate() {
        let (x, y) = (i as u32 % w + x0, i as u32 / w + y0);
        let o = ((y * out.width + x) * 3) as usize;
        let a = px[3] as f32 / 255.0;
        for (ch, src) in [px[2], px[1], px[0]].iter().enumerate() {
            out.pixels[o + ch] = (*src as f32 + out.pixels[o + ch] as f32 * (1.0 - a)).round() as u8;
        }
    }
}

fn write_png(path: &str, out: &textrender::Canvas) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, out.width, out.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&out.pixels)).expect("ghi PNG");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut preview_path = None;
    let mut panel_path = None;
    let mut osd_path = None;
    let mut launcher_path = None;
    let mut page = String::from("main");
    let (mut width, mut scale, mut desk) = (1280u32, 1.0f32, 2u8);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--preview" => preview_path = args.next(),
            "--preview-panel" => panel_path = args.next(),
            "--preview-osd" => osd_path = args.next(),
            "--preview-launcher" => launcher_path = args.next(),
            "--page" => page = args.next().unwrap_or_default(),
            "--width" => width = args.next().and_then(|v| v.parse().ok()).expect("--width cần một số"),
            "--scale" => scale = args.next().and_then(|v| v.parse().ok()).expect("--scale cần một số"),
            "--desk" => desk = args.next().and_then(|v| v.parse().ok()).expect("--desk cần 1, 2 hoặc 3"),
            // In ra file biểu tượng tab dùng cho từng app_id (xem cửa sổ nào lấy hình nào).
            "--icon-for" => {
                let mut finder = icons::IconFinder::for_apps();
                let icon_names = desktop::icon_map(&desktop::load_all());
                for id in args.by_ref() {
                    let path = finder.find_app_icon(&id, &icon_names, 32);
                    println!("{id}\t{}", path.map_or("(không có)".into(), |p| p.display().to_string()));
                }
                return;
            }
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
    if let Some(path) = panel_path {
        preview_panel(&path, scale, &page);
        return;
    }
    if let Some(path) = osd_path {
        preview_osd(&path, scale);
        return;
    }
    if let Some(path) = launcher_path {
        preview_launcher(&path, scale);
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
