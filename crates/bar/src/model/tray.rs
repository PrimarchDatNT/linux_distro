//! Khay ứng dụng chạy nền: mô hình (app, biểu tượng, menu, việc người dùng làm). Phần đọc giá trị
//! D-Bus (StatusNotifierItem, com.canonical.dbusmenu) và nói chuyện với app ở `services::tray`.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use ui_kit::Icon;

/// Trạng thái app báo cho khay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    /// Đang chạy nền, không cần chú ý (khay có thể ẩn).
    Passive,
    #[default]
    Active,
    /// Cần chú ý (tin nhắn mới…).
    NeedsAttention,
}

impl Status {
    pub fn parse(s: &str) -> Self {
        match s {
            "Passive" => Status::Passive,
            "NeedsAttention" => Status::NeedsAttention,
            _ => Status::Active,
        }
    }
}

/// Một app trong khay.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrayItem {
    /// Tên dịch vụ như watcher ghi (`:1.42` hoặc `:1.42/đường/dẫn`); dùng làm khoá.
    pub key: String,
    pub id: String,
    pub title: String,
    pub status: Status,
    pub icon: Option<Icon>,
    pub tooltip: String,
    /// Có menu (dbusmenu).
    pub has_menu: bool,
    /// App chỉ có menu, bấm trái cũng là mở menu.
    pub item_is_menu: bool,
}

impl TrayItem {
    /// Tên để hiện: tiêu đề, không có thì Id.
    pub fn name(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.tooltip.is_empty() {
            &self.tooltip
        } else {
            &self.id
        }
    }
}

/// Dấu ở đầu mục menu bật/tắt được.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Toggle {
    #[default]
    None,
    Check(bool),
    Radio(bool),
}

/// Một mục menu (dbusmenu).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub toggle: Toggle,
    pub children: Vec<MenuItem>,
}

/// Việc người dùng làm với khay.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayAction {
    /// Bấm trái: mở cửa sổ của app.
    Activate { key: String, x: i32, y: i32 },
    /// Bấm giữa.
    Secondary { key: String, x: i32, y: i32 },
    /// Cuộn chuột: `delta` theo quy ước của KDE, 120 mỗi nấc, dương khi cuộn lên (hoặc sang trái).
    Scroll { key: String, delta: i32, horizontal: bool },
    /// Lấy menu của app (trả về qua `TrayUpdate::Menu`).
    OpenMenu { key: String },
    /// Bấm một mục menu.
    MenuEvent { key: String, id: i32 },
}

/// Tin từ luồng khay gửi về giao diện.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayUpdate {
    Items(Vec<TrayItem>),
    Menu { key: String, items: Vec<MenuItem> },
    /// Đã gọi Activate (bấm trái) cho app của tiến trình `pid`.
    Activated { pid: u32 },
}

/// Biểu tượng mẫu: hình vuông bo góc một màu, cho ảnh xem trước.
fn sample_icon(rgb: [u8; 3]) -> Icon {
    let n = 32u32;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = ((x as f32 - 15.5).abs() - 9.0, (y as f32 - 15.5).abs() - 9.0);
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 6.0;
            let a = (0.5 - d).clamp(0.0, 1.0);
            let a8 = (a * 255.0) as u32;
            rgba.extend_from_slice(&[(rgb[0] as u32 * a8 / 255) as u8, (rgb[1] as u32 * a8 / 255) as u8, (rgb[2] as u32 * a8 / 255) as u8, a8 as u8]);
        }
    }
    Icon { w: n, h: n, rgba }
}

/// App mẫu trong khay, cho ảnh xem trước.
pub fn sample_items() -> Vec<TrayItem> {
    let item = |key: &str, title: &str, rgb, status, menu| TrayItem {
        key: key.into(),
        id: title.to_lowercase(),
        title: title.into(),
        status,
        icon: Some(sample_icon(rgb)),
        tooltip: String::new(),
        has_menu: menu,
        item_is_menu: false,
    };
    vec![
        item(":1.20", "Telegram", [0x47, 0x85, 0xeb], Status::NeedsAttention, true),
        item(":1.21", "Steam", [0x90, 0x59, 0xc8], Status::Active, true),
        item(":1.22", "Discord", [0x58, 0x65, 0xf2], Status::Active, true),
        item(":1.23", "Fcitx Input Method", [0x41, 0xc7, 0x7c], Status::Passive, true),
    ]
}

/// Menu mẫu, cho ảnh xem trước.
pub fn sample_menu() -> Vec<MenuItem> {
    let m = |id, label: &str| MenuItem { id, label: label.into(), enabled: true, visible: true, ..Default::default() };
    vec![
        m(1, "Open Telegram"),
        MenuItem { id: 2, separator: true, visible: true, ..Default::default() },
        MenuItem { toggle: Toggle::Check(true), ..m(3, "Do not disturb") },
        MenuItem { children: vec![m(41, "Online"), m(42, "Away")], ..m(4, "Status") },
        MenuItem { enabled: false, ..m(5, "Update (none)") },
        MenuItem { id: 6, separator: true, visible: true, ..Default::default() },
        m(7, "Quit"),
    ]
}
