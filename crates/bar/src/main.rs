//! Thanh bar của distro.
//!
//! Trên Linux, bar chạy dạng layer-shell trên compositor: giữ 34 px trên cùng màn hình, nhận danh
//! sách cửa sổ qua IPC (crate `ipc`) và gửi lệnh khi bấm. Bar tự vẽ bằng CPU với `textrender`
//! (kiểu chữ mặc định của distro), không cần GPU.
//!
//! ```sh
//! bar                              # chạy thật (compositor thường tự mở bar)
//! bar --preview bar.png [--width 1280] [--scale 2] [--desk 3] [--windows 20] [--loading MS]   # xuất ảnh xem trước, chạy cả trên macOS
//!                                  # (--loading: spinner lúc vừa vào phiên, khung lúc MS mili giây)
//! bar --preview-panel bang.png [--page main|wifi|bt|tray|night|clipboard|clipboard-qr|clipboard-edit|display|display-keep|accent|accent-edit|accent-typed|windows|tab-menu] [--scale 2]   # xem trước trung tâm điều khiển
//! bar --preview… [--accent 3daee9]   # xem trước với màu nhấn khác
//! bar --preview-osd muc.png [--scale 2]   # xem trước bảng mức âm lượng / độ sáng
//! bar --preview-launcher menu.png [--scale 2]   # xem trước menu ứng dụng
//! ```

// Tầng (ai được dùng ai: xem README, mục Cấu trúc):
// - model: dữ liệu và luật thuần (trạng thái máy, khay, trình phát nhạc, app), mọi hệ điều hành, có test;
// - ui: vẽ bằng CPU và tìm chỗ bấm (thanh bar, trung tâm điều khiển, menu ứng dụng, bảng mức);
// - services: luồng chạy nền nói chuyện với D-Bus, udev, công cụ dòng lệnh, file;
// - link: nói chuyện với compositor (trait `CompositorLink`, bản thật qua socket IPC);
// - app: nối tất cả lại trên Wayland (layer-shell), nhận sự kiện, gửi lệnh cho compositor.
mod link;
mod model;
mod services;
mod ui;
#[cfg(target_os = "linux")]
mod app;

fn preview(path: &str, width: u32, scale: f32, desk: u8, extra_windows: usize, loading: Option<u64>) {
    let Some(mut fonts) = ui::bar::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut state = ui::bar::sample_state();
    state.desk = desk;
    // `--windows N`: thêm N cửa sổ mẫu vào desktop đang xem (xem dải tab khi không đủ chỗ).
    let apps = ["firefox", "org.kde.konsole", "org.kde.dolphin", "slack", "code", "org.kde.kate"];
    for i in 0..extra_windows {
        let app_id = apps[i % apps.len()].to_string();
        state.windows.push(ipc::WindowInfo { id: 100 + i as u64, title: format!("Cửa sổ {i}"), app_id, desk, minimized: false, pid: Some(4000 + i as u32) });
    }
    state.focused = state.current().last().map(|w| w.id);
    let sys = model::system::sample();
    let tray = model::tray::sample_items();
    // Biểu tượng app trên tab: tìm như thanh bar thật (file .desktop của máy, hình app cài, Papirus).
    let mut finder = services::icons::IconFinder::for_apps();
    let icon_names = model::apps::icon_map(&services::apps::load_all());
    let px = (ui::bar::TAB_ICON * scale).round() as u32;
    let tab_icons = state.windows.iter().map(|w| (w.app_id.clone(), finder.load_app_icon(&w.app_id, &icon_names, px))).collect();
    let frame = ui::bar::Frame {
        state: &state,
        clock: &platform::time::clock(),
        hover: Some(ui::bar::Hit::Tab(3)),
        system: &sys,
        panel_open: false,
        tray: &tray,
        clipboard: Some(false),
        tab_scroll: 0,
        reveal_focused: true,
        startup: loading.map(|ms| model::startup::Startup::dots(std::time::Duration::from_millis(ms))),
        names: &model::apps::name_map(&model::apps::sample_apps()),
        tab_icons: &tab_icons,
    };
    let (canvas, _, _) = ui::bar::draw(&mut fonts, &frame, width, scale);
    ui_kit::png::save(path, &canvas);
    println!("{path}");
}

/// Ảnh xem trước trung tâm điều khiển với trạng thái mẫu, đặt trên nền tối như trên màn hình.
fn preview_panel(path: &str, scale: f32, page: &str) {
    let Some(mut fonts) = ui::bar::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut sys = model::system::sample();
    let mut ui = ui::panel::Ui::default();
    let clip = model::clipboard::sample();
    let night = ipc::NightLight {
        available: true,
        enabled: true,
        active: true,
        temperature: 4500,
        schedule: Some(("17:16".into(), "06:21".into())),
        sun: true,
    };
    match page {
        "tab-menu" => {
            ui.page = ui::panel::Page::TabMenu;
            ui.tab_menu = Some(6);
            ui.hover = Some(ui::panel::PanelHit::TabMenu(ui::panel::TabAction::Close));
        }
        "windows" => {
            ui.page = ui::panel::Page::Windows;
            ui.hover = Some(ui::panel::PanelHit::Window(5));
        }
        "display" => {
            ui.page = ui::panel::Page::Display;
            ui.hover = Some(ui::panel::PanelHit::DisplayResolution(0, 3840, 2160));
        }
        "display-keep" => {
            ui.page = ui::panel::Page::Display;
            ui.display_confirm = Some(12);
            ui.hover = Some(ui::panel::PanelHit::DisplayKeep);
        }
        "night" => {
            ui.page = ui::panel::Page::NightLight;
            ui.hover = Some(ui::panel::PanelHit::NightTemp);
        }
        "accent" => {
            ui.page = ui::panel::Page::Accent;
            ui.hover = Some(ui::panel::PanelHit::AccentPreset(2));
        }
        "accent-edit" => {
            ui.page = ui::panel::Page::Accent;
            ui.accent_input = Some("e85c".into());
        }
        "accent-typed" => {
            ui.page = ui::panel::Page::Accent;
            ui.accent_input = Some("3daee9".into());
            ui.hover = Some(ui::panel::PanelHit::AccentField);
        }
        "clipboard" => {
            ui.page = ui::panel::Page::Clipboard;
            ui.clip_query = String::new();
            ui.clip_selected = 1;
            ui.hover = Some(ui::panel::PanelHit::ClipItem(3));
        }
        "clipboard-qr" => {
            ui.page = ui::panel::Page::Clipboard;
            ui.clip_view = ui::panel::ClipView::Qr(5);
            ui.clip_note = Some("QR code copied as an image".into());
        }
        "clipboard-edit" => {
            ui.page = ui::panel::Page::Clipboard;
            ui.clip_view = ui::panel::ClipView::Edit;
            let text = "fn main() {\n    println!(\"hello\");\n}\n\nMột dòng chữ tiếng Việt rất dài để xem ô sửa tự ngắt dòng theo bề rộng khung như thế nào";
            let mut ed = model::editor::Editor::new(4, text.into());
            ed.cursor = 14;
            ui.clip_edit = Some(ed);
            ui.hover = Some(ui::panel::PanelHit::ClipEditSave);
        }
        "clipboard-search" => {
            ui.page = ui::panel::Page::Clipboard;
            ui.clip_query = "tieng".into();
            ui.clip_confirm_clear = true;
        }
        "wifi" => {
            ui.page = ui::panel::Page::Wifi;
            ui.password = Some(("TP-Link_5G".into(), 6));
            ui.hover = Some(ui::panel::PanelHit::Network(1));
            sys.busy = Some("Scanning for networks…".into());
        }
        "tray" => {
            ui.page = ui::panel::Page::Tray;
            ui.tray_key = Some(":1.20".into());
            ui.hover = Some(ui::panel::PanelHit::MenuItem(4));
        }
        "bt" => {
            ui.page = ui::panel::Page::Bluetooth;
            ui.hover = Some(ui::panel::PanelHit::Device(1));
            if let Some(bt) = sys.bluetooth.as_mut() {
                bt.scanning = true;
            }
        }
        _ => {
            ui.hover = Some(ui::panel::PanelHit::WifiOpen);
            ui.confirm = Some(ui::panel::Power::PowerOff);
        }
    }
    let today = chrono::Local::now().date_naive();
    let tray = model::tray::sample_items();
    let menu = model::tray::sample_menu();
    let player = model::player::sample_player();
    let outputs = model::display::sample();
    let state = ui::bar::sample_state();
    let names = model::apps::name_map(&model::apps::sample_apps());
    let icons = std::collections::HashMap::new();
    let extra = ui::panel::Extra { clip: &clip, clip_available: true, night: &night, outputs: &outputs, state: &state, names: &names, icons: &icons };
    let drawn = ui::panel::draw(&mut fonts, &sys, &tray, Some(&menu), Some(&player), &extra, &ui, today, scale);
    let argb = ui::popup_argb(&drawn.canvas, scale, ui::panel::RADIUS);
    let m = (16.0 * scale) as u32;
    let mut out = textrender::Canvas::new(drawn.canvas.width + 2 * m, drawn.canvas.height + 2 * m, ui_kit::palette::WALLPAPER);
    ui_kit::shape::blend_premultiplied(&mut out, &argb, drawn.canvas.width, m, m);
    ui_kit::png::save(path, &out);
    println!("{path} ({} pixel logic)", drawn.height);
}

/// Ảnh xem trước các kiểu bảng mức, xếp chồng.
fn preview_osd(path: &str, scale: f32) {
    let Some(mut fonts) = ui::bar::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let kinds = [
        ui::osd::Osd::Volume { level: 0.45, muted: false },
        ui::osd::Osd::Volume { level: 0.45, muted: true },
        ui::osd::Osd::Brightness { level: 0.8 },
        ui::osd::Osd::Mic { muted: true },
        ui::osd::Osd::Media {
            icon: ui::glyphs::I_PLAY,
            title: "A very long song title to test truncation (extended mix)".into(),
            subtitle: "Some Artist · Spotify".into(),
        },
        ui::osd::Osd::Media { icon: ui::glyphs::I_NEXT, title: "mpv".into(), subtitle: String::new() },
        ui::osd::Osd::no_player(),
        ui::osd::Osd::no_backlight(),
    ];
    let m = (16.0 * scale) as u32;
    let (w, h) = ((ui::osd::WIDTH * scale).round() as u32, (ui::osd::HEIGHT * scale).round() as u32);
    let mut out = textrender::Canvas::new(w + 2 * m, (h + m) * kinds.len() as u32 + m, ui_kit::palette::WALLPAPER);
    for (i, kind) in kinds.iter().enumerate() {
        let canvas = ui::osd::draw(&mut fonts, kind, scale);
        let argb = ui::popup_argb(&canvas, scale, ui::osd::RADIUS);
        ui_kit::shape::blend_premultiplied(&mut out, &argb, canvas.width, m, m + i as u32 * (h + m));
    }
    ui_kit::png::save(path, &out);
    println!("{path}");
}

/// Ảnh xem trước menu ứng dụng: chưa gõ gì (app hay mở trước), và đang tìm "trinh".
fn preview_launcher(path: &str, scale: f32) {
    let Some(mut fonts) = ui::bar::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let mut apps = model::apps::sample_apps();
    apps.sort_by_key(|a| model::apps::fold(&a.name));
    let counts = std::collections::HashMap::from([("org.kde.konsole.desktop".to_string(), 9), ("firefox.desktop".to_string(), 4)]);
    // Một biểu tượng mẫu (dải màu) cho Konsole, các app khác hiện chữ cái đầu.
    let size = 64u32;
    let rgba = (0..size * size).flat_map(|i| [0x41, 0xc7 - (i / size) as u8, 0x7c, 255]).collect();
    let icons = std::collections::HashMap::from([("utilities-terminal".to_string(), Some(ui_kit::Icon { w: size, h: size, rgba }))]);
    let mut states = Vec::new();
    let mut l = ui::launcher::Launcher::default();
    l.refresh(&apps, &counts);
    l.hover = Some(2);
    states.push(l);
    let mut l = ui::launcher::Launcher { query: "trinh".into(), ..Default::default() };
    l.refresh(&apps, &counts);
    l.move_by(1);
    states.push(l);
    let m = (16.0 * scale) as u32;
    let (w, h) = ((ui::launcher::WIDTH * scale).round() as u32, (ui::launcher::HEIGHT * scale).round() as u32);
    let mut out = textrender::Canvas::new(w + 2 * m, (h + m) * states.len() as u32 + m, ui_kit::palette::WALLPAPER);
    for (i, l) in states.iter().enumerate() {
        let canvas = ui::launcher::draw(&mut fonts, &apps, l, &icons, scale);
        let argb = ui::popup_argb(&canvas, scale, ui::launcher::RADIUS);
        ui_kit::shape::blend_premultiplied(&mut out, &argb, canvas.width, m, m + i as u32 * (h + m));
    }
    ui_kit::png::save(path, &out);
    println!("{path}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut preview_path = None;
    let mut panel_path = None;
    let mut osd_path = None;
    let mut launcher_path = None;
    let mut page = String::from("main");
    let (mut width, mut scale, mut desk, mut extra_windows) = (1280u32, 1.0f32, 2u8, 0usize);
    let mut loading = None;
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
            "--windows" => extra_windows = args.next().and_then(|v| v.parse().ok()).expect("--windows cần một số"),
            "--loading" => loading = Some(args.next().and_then(|v| v.parse().ok()).expect("--loading cần số mili giây")),
            // Ảnh xem trước với màu nhấn khác (mặc định: màu mặc định, không đọc cấu hình).
            "--accent" => ui_kit::palette::set_accent(
                args.next().as_deref().and_then(ui_kit::palette::parse_hex).expect("--accent cần mã màu, ví dụ 3daee9"),
            ),
            // In ra file biểu tượng tab dùng cho từng app_id (xem cửa sổ nào lấy hình nào).
            "--icon-for" => {
                let mut finder = services::icons::IconFinder::for_apps();
                let icon_names = model::apps::icon_map(&services::apps::load_all());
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
        preview(&path, width, scale, desk, extra_windows, loading);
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
