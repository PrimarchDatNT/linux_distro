//! Trung tâm điều khiển: bảng mở từ thanh bar (bấm nhóm biểu tượng trạng thái hoặc đồng hồ).
//!
//! - Trang chính: ô bật/tắt Wi-Fi và Bluetooth (bấm vòng tròn để bật/tắt, bấm phần còn lại để mở
//!   danh sách), thanh trượt âm lượng và độ sáng, pin, lịch tháng, hàng nút nguồn.
//! - Trang Wi-Fi: các mạng tìm thấy, bấm để kết nối, mạng có mật khẩu thì hiện ô nhập ngay dưới.
//! - Trang Bluetooth: thiết bị đã ghép đôi (bấm để kết nối/ngắt), thiết bị mới (bấm để ghép đôi).
//!
//! File này chỉ vẽ (CPU, textrender) và cho biết vùng bấm; dùng chung cho bản chạy thật và bản xem
//! trước PNG. Toạ độ tính bằng pixel logic, nhân `scale` khi vẽ.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use chrono::{Datelike, Duration, NaiveDate};
use textrender::{Canvas, Renderer, Rgb};

use crate::draw::{ACCENT, DIM, FG, Fonts, LINE, MUTED, ON_ACCENT, RED};
use crate::mprismodel::{Playback, Player};
use crate::osd::{I_NEXT, I_PAUSE, I_PLAY, I_PREV};
use crate::system::{BtDevice, Network, System};
use crate::traymodel::{self, MenuItem, Status, Toggle, TrayItem};

/// Bề rộng bảng, pixel logic.
pub const WIDTH: f32 = 360.0;
const PAD: f32 = 14.0;
/// Bo góc của bảng.
pub const RADIUS: f32 = 12.0;

pub(crate) const BG: Rgb = [0x23, 0x23, 0x23];
const TILE: Rgb = [0x2e, 0x2e, 0x2e];
const TILE_HOVER: Rgb = [0x38, 0x38, 0x38];
pub(crate) const TRACK: Rgb = [0x3d, 0x3d, 0x3d];
const FIELD: Rgb = [0x1b, 0x1b, 0x1b];

pub(crate) const I_WIFI: &str = "\u{f1eb}";
/// Wi-Fi đang tắt.
pub(crate) const I_WIFI_OFF: &str = "\u{f05aa}";
pub(crate) const I_BT: &str = "\u{f00af}";
const I_RIGHT: &str = "\u{f054}";
const I_LEFT: &str = "\u{f053}";
const I_CHECK: &str = "\u{f00c}";
const I_LOCK: &str = "\u{f023}";
const I_REFRESH: &str = "\u{f021}";
const I_SEARCH: &str = "\u{f002}";
const I_SUN: &str = "\u{f05a8}";
const I_BOLT: &str = "\u{f0e7}";
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

/// Trang đang xem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    Wifi,
    Bluetooth,
    /// Menu của một app trong khay (`Ui::tray_key`).
    Tray,
}

/// Nút nguồn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Logout,
    Suspend,
    Reboot,
    PowerOff,
}

impl Power {
    const ALL: [Power; 5] = [Power::Lock, Power::Logout, Power::Suspend, Power::Reboot, Power::PowerOff];

    fn icon(self) -> &'static str {
        match self {
            Power::Lock => I_LOCK,
            Power::Logout => "\u{f08b}",
            Power::Suspend => "\u{f186}",
            Power::Reboot => I_REFRESH,
            Power::PowerOff => "\u{f011}",
        }
    }

    /// Việc nguy hiểm (mất việc đang làm) thì phải bấm hai lần.
    pub fn needs_confirm(self) -> bool {
        matches!(self, Power::Logout | Power::Reboot | Power::PowerOff)
    }

    fn confirm_text(self) -> &'static str {
        match self {
            Power::Logout => "Click again to log out",
            Power::Reboot => "Click again to restart",
            _ => "Click again to shut down",
        }
    }
}

/// Chỗ bấm trong bảng.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelHit {
    WifiToggle,
    WifiOpen,
    BtToggle,
    BtOpen,
    Mute,
    /// Thanh trượt âm lượng: giá trị lấy theo vị trí con trỏ.
    Volume,
    Brightness,
    MonthPrev,
    MonthNext,
    MonthToday,
    Power(Power),
    Back,
    /// Công tắc bật/tắt ở đầu trang Wi-Fi/Bluetooth.
    Switch,
    /// Tìm lại mạng / tìm thiết bị.
    Scan,
    Network(usize),
    PasswordConnect,
    PasswordCancel,
    Device(usize),
    /// Một app trong mục "Background apps" (chỉ số trong danh sách khay).
    TrayItem(usize),
    /// Một mục trong menu của app.
    MenuItem(i32),
    /// Nút của ô "đang phát".
    MediaPrev,
    MediaPlayPause,
    MediaNext,
}

/// Một vùng bấm được (pixel logic, gốc là góc trên trái của bảng).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PRegion {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub hit: PanelHit,
}

/// Vùng bấm dưới điểm (x, y); vùng thêm trước được ưu tiên (nút nhỏ thêm trước ô lớn chứa nó).
pub fn hit_test(regions: &[PRegion], x: f32, y: f32) -> Option<PanelHit> {
    regions.iter().find(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|r| r.hit)
}

/// Tỉ lệ (0 tới 1) của điểm `x` trên thanh trượt của vùng `region`.
pub fn slider_value(region: &PRegion, x: f32) -> f32 {
    let (x0, x1) = (region.x + SLIDER_INSET, region.x + region.w - SLIDER_INSET);
    ((x - x0) / (x1 - x0)).clamp(0.0, 1.0)
}

const SLIDER_INSET: f32 = 8.0;

/// Trạng thái giao diện của bảng (không phải trạng thái máy).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ui {
    pub page: Page,
    /// Lệch bao nhiêu tháng so với tháng hiện tại.
    pub month: i32,
    pub hover: Option<PanelHit>,
    /// Đang nhập mật khẩu cho mạng này, và số ký tự đã gõ (mật khẩu không bao giờ vào phần vẽ).
    pub password: Option<(String, usize)>,
    /// Nút nguồn đang chờ bấm lần hai.
    pub confirm: Option<Power>,
    /// App đang xem menu (trang `Page::Tray`).
    pub tray_key: Option<String>,
    /// Đường vào menu con: id các mục đã bấm, từ gốc.
    pub menu_path: Vec<i32>,
}

/// Các mục của menu con đang xem, theo `path` (id các mục từ gốc).
pub fn submenu<'a>(menu: &'a [MenuItem], path: &[i32]) -> &'a [MenuItem] {
    let mut cur = menu;
    for id in path {
        match cur.iter().find(|m| m.id == *id) {
            Some(m) => cur = &m.children,
            None => break,
        }
    }
    cur
}

/// Tháng lệch `offset` tháng so với ngày `today`: (năm, tháng).
pub fn shifted_month(today: NaiveDate, offset: i32) -> (i32, u32) {
    let m = today.year() * 12 + today.month0() as i32 + offset;
    (m.div_euclid(12), m.rem_euclid(12) as u32 + 1)
}

/// 42 ô của lịch tháng (6 hàng × 7 cột, tuần bắt đầu từ thứ Hai): ngày và có thuộc tháng đang xem.
pub fn month_grid(year: i32, month: u32) -> Vec<(NaiveDate, bool)> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("tháng hợp lệ");
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    (0..42)
        .map(|i| {
            let d = start + Duration::days(i);
            (d, d.month() == month)
        })
        .collect()
}

/// Ảnh của bảng và các vùng bấm.
pub struct Drawn {
    pub canvas: Canvas,
    pub regions: Vec<PRegion>,
    /// Chiều cao bảng, pixel logic.
    pub height: f32,
}

struct Painter<'a> {
    c: &'a mut Canvas,
    k: f32,
    regions: Vec<PRegion>,
    hover: Option<PanelHit>,
}

impl Painter<'_> {
    fn measure(&self, r: &mut Renderer, s: &str, size: f32) -> f32 {
        r.measure(s, size * self.k) / self.k
    }

    /// Chữ có đường chân chữ tại `baseline`; trả về bề rộng.
    fn text(&mut self, r: &mut Renderer, s: &str, size: f32, x: f32, baseline: f32, color: Rgb) -> f32 {
        let k = self.k;
        self.c.draw_text_with(r, s, size * k, (x * k).round(), (baseline * k).round(), color) / k
    }

    /// Đường chân chữ để chữ nằm giữa theo chiều dọc quanh `cy`.
    fn mid(&self, r: &Renderer, size: f32, cy: f32) -> f32 {
        let lm = r.font().line_metrics(size * self.k);
        (cy * self.k + (lm.ascent - lm.descent) / 2.0) / self.k
    }

    /// Chữ căn giữa theo cả hai chiều quanh (cx, cy).
    fn centered(&mut self, r: &mut Renderer, s: &str, size: f32, cx: f32, cy: f32, color: Rgb) {
        let w = self.measure(r, s, size);
        let base = self.mid(r, size, cy);
        self.text(r, s, size, cx - w / 2.0, base, color);
    }

    fn right(&mut self, r: &mut Renderer, s: &str, size: f32, x_end: f32, cy: f32, color: Rgb) {
        let w = self.measure(r, s, size);
        let base = self.mid(r, size, cy);
        self.text(r, s, size, x_end - w, base, color);
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgb) {
        let k = self.k;
        self.c.fill_round_rect(x * k, y * k, w * k, h * k, radius * k, color);
    }

    fn region(&mut self, x: f32, y: f32, w: f32, h: f32, hit: PanelHit) {
        self.regions.push(PRegion { x, y, w, h, hit });
    }

    fn hovered(&self, hit: PanelHit) -> bool {
        self.hover == Some(hit)
    }

    /// Ảnh vuông cỡ `size` tại (x, y), bo góc `radius`; góc bo hoà vào màu nền `bg`.
    fn image(&mut self, icon: &traymodel::Icon, x: f32, y: f32, size: f32, radius: f32, bg: Rgb) {
        let k = self.k;
        let (px, py, ps) = ((x * k).round() as i32, (y * k).round() as i32, (size * k).round() as u32);
        traymodel::draw_icon(self.c, icon, px, py, ps);
        let (half, rr) = (ps as f32 / 2.0, radius * k);
        for yy in 0..ps {
            for xx in 0..ps {
                let qx = (xx as f32 + 0.5 - half).abs() - (half - rr);
                let qy = (yy as f32 + 0.5 - half).abs() - (half - rr);
                if qx <= 0.0 || qy <= 0.0 {
                    continue; // ngoài bốn góc bo
                }
                let a = (0.5 - (qx.hypot(qy) - rr)).clamp(0.0, 1.0);
                let (cx, cy) = (px + xx as i32, py + yy as i32);
                if cx < 0 || cy < 0 || cx as u32 >= self.c.width || cy as u32 >= self.c.height {
                    continue;
                }
                let o = ((cy as u32 * self.c.width + cx as u32) * 3) as usize;
                for ch in 0..3 {
                    let v = self.c.pixels[o + ch] as f32 * a + bg[ch] as f32 * (1.0 - a);
                    self.c.pixels[o + ch] = v.round() as u8;
                }
            }
        }
    }

    fn separator(&mut self, y: f32) {
        let k = self.k;
        let t = k.round().max(1.0) as u32;
        self.c.fill_rect((PAD * k).round() as i32, (y * k).round() as i32, ((WIDTH - 2.0 * PAD) * k).round() as u32, t, LINE);
    }
}

/// Cắt bớt chữ cho vừa `max` (pixel logic), thêm "…".
fn fit(p: &Painter, r: &mut Renderer, text: &str, size: f32, max: f32) -> String {
    if p.measure(r, text, size) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.pop().is_some() {
        let s = chars.iter().collect::<String>() + "…";
        if p.measure(r, &s, size) <= max {
            return s;
        }
    }
    "…".into()
}

/// Biểu tượng cường độ sóng Wi-Fi (Material Design trong Nerd Font).
pub fn wifi_icon(signal: u8) -> &'static str {
    match signal {
        0..=24 => "\u{f091f}",
        25..=49 => "\u{f0922}",
        50..=74 => "\u{f0925}",
        _ => "\u{f0928}",
    }
}

/// Biểu tượng âm lượng.
pub fn volume_icon(volume: f32, muted: bool) -> &'static str {
    if muted {
        "\u{f075f}"
    } else if volume <= 0.001 {
        "\u{f026}"
    } else if volume < 0.5 {
        "\u{f027}"
    } else {
        "\u{f028}"
    }
}

/// Biểu tượng pin theo mức.
pub fn battery_icon(percent: u8) -> &'static str {
    match percent {
        0..=12 => "\u{f244}",
        13..=37 => "\u{f243}",
        38..=62 => "\u{f242}",
        63..=87 => "\u{f241}",
        _ => "\u{f240}",
    }
}

fn device_icon(d: &BtDevice) -> &'static str {
    let i = d.icon.as_str();
    if i.starts_with("audio") {
        "\u{f025}"
    } else if i == "input-keyboard" {
        "\u{f11c}"
    } else if i.starts_with("input-mouse") || i == "input-tablet" {
        "\u{f245}"
    } else if i == "input-gaming" {
        "\u{f11b}"
    } else if i == "phone" {
        "\u{f10b}"
    } else if i == "computer" {
        "\u{f109}"
    } else {
        I_BT
    }
}

/// Vẽ bảng điều khiển ở tỉ lệ `scale` cho trạng thái máy `sys`, khay `tray` (kèm menu của app
/// đang xem, nếu đã lấy về) và giao diện `ui`; `today` để vẽ lịch.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    fonts: &mut Fonts,
    sys: &System,
    tray: &[TrayItem],
    menu: Option<&[MenuItem]>,
    player: Option<&Player>,
    ui: &Ui,
    today: NaiveDate,
    scale: f32,
) -> Drawn {
    let k = scale;
    // Vẽ lên một ảnh đủ cao rồi cắt theo chiều cao thật.
    let mut canvas = Canvas::new((WIDTH * k).round() as u32, (1100.0 * k).round() as u32, BG);
    let mut p = Painter { c: &mut canvas, k, regions: Vec::new(), hover: ui.hover };
    let Fonts { regular, bold } = fonts;
    let y = match ui.page {
        Page::Main => main_page(&mut p, regular, bold, sys, tray, player, ui, today),
        Page::Wifi => wifi_page(&mut p, regular, bold, sys, ui),
        Page::Bluetooth => bt_page(&mut p, regular, bold, sys, ui),
        Page::Tray => tray_page(&mut p, regular, bold, tray, menu, ui),
    };
    let height = y.ceil();
    let regions = std::mem::take(&mut p.regions);
    let h_px = ((height * k).round() as u32).max(1);
    let canvas = canvas.crop(0, 0, canvas.width, h_px);
    Drawn { canvas, regions, height }
}

#[allow(clippy::too_many_arguments)]
fn main_page(
    p: &mut Painter,
    r: &mut Renderer,
    b: &mut Renderer,
    sys: &System,
    tray: &[TrayItem],
    player: Option<&Player>,
    ui: &Ui,
    today: NaiveDate,
) -> f32 {
    let mut y = PAD;
    // Hai ô Wi-Fi và Bluetooth.
    let tw = (WIDTH - 2.0 * PAD - 10.0) / 2.0;
    let wifi_sub = match &sys.wifi {
        None => "Unavailable".to_string(),
        Some(w) if !w.enabled => "Off".into(),
        Some(w) => w.active().map_or("Not connected".into(), |n| n.ssid.clone()),
    };
    let wifi_icon = sys.wifi.as_ref().and_then(|w| w.active()).map_or(I_WIFI, |n| wifi_icon(n.signal));
    let wifi_on = sys.wifi.as_ref().is_some_and(|w| w.enabled);
    tile(p, r, b, PAD, y, tw, wifi_icon, "Wi-Fi", &wifi_sub, wifi_on, sys.wifi.is_some(), PanelHit::WifiToggle, PanelHit::WifiOpen);
    let bt_sub = match &sys.bluetooth {
        None => "Unavailable".to_string(),
        Some(bt) if !bt.powered => "Off".into(),
        Some(bt) => {
            let names: Vec<&str> = bt.connected().map(|d| d.name.as_str()).collect();
            if names.is_empty() { "On".into() } else { names.join(", ") }
        }
    };
    let bt_on = sys.bluetooth.as_ref().is_some_and(|b| b.powered);
    tile(p, r, b, PAD + tw + 10.0, y, tw, I_BT, "Bluetooth", &bt_sub, bt_on, sys.bluetooth.is_some(), PanelHit::BtToggle, PanelHit::BtOpen);
    y += 58.0 + 12.0;

    // Thanh trượt.
    if let Some(a) = sys.audio {
        slider(p, r, y, volume_icon(a.volume, a.muted), a.volume.min(1.0), a.muted, Some(PanelHit::Mute), PanelHit::Volume);
        y += 34.0;
    }
    if let Some(level) = sys.brightness {
        slider(p, r, y, I_SUN, level, false, None, PanelHit::Brightness);
        y += 34.0;
    }
    if let Some(bat) = sys.battery {
        let cy = y + 11.0;
        let icon_w = p.measure(r, battery_icon(bat.percent), 14.0);
        let base = p.mid(r, 14.0, cy);
        let color = if bat.percent <= 15 && !bat.charging { RED } else { MUTED };
        p.text(r, battery_icon(bat.percent), 14.0, PAD + 2.0, base, color);
        let mut x = PAD + 2.0 + icon_w + 10.0;
        if bat.charging {
            let base = p.mid(r, 12.0, cy);
            x += p.text(r, I_BOLT, 12.0, x, base, ACCENT) + 6.0;
        }
        let text = if bat.full {
            "Fully charged".to_string()
        } else if bat.charging {
            format!("{}% · Charging", bat.percent)
        } else {
            format!("{}% remaining", bat.percent)
        };
        let base = p.mid(r, 12.0, cy);
        p.text(r, &text, 12.0, x, base, MUTED);
        y += 26.0;
    }

    if let Some(pl) = player {
        y += 6.0;
        media_card(p, r, b, y, pl);
        y += MEDIA_H + 6.0;
    }

    if !tray.is_empty() {
        p.separator(y + 4.0);
        y += 14.0;
        y = tray_section(p, r, y, tray);
    }

    p.separator(y + 4.0);
    y += 16.0;
    y = calendar(p, r, b, y, ui, today);
    p.separator(y + 4.0);
    y += 18.0;

    // Hàng nút nguồn.
    let n = Power::ALL.len() as f32;
    let d = 40.0;
    let gap = (WIDTH - 2.0 * PAD - n * d) / (n - 1.0);
    for (i, pw) in Power::ALL.iter().enumerate() {
        let x = PAD + i as f32 * (d + gap);
        let confirm = ui.confirm == Some(*pw);
        let bg = if confirm {
            RED
        } else if p.hovered(PanelHit::Power(*pw)) {
            TILE_HOVER
        } else {
            TILE
        };
        p.rect(x, y, d, d, d / 2.0, bg);
        p.centered(r, pw.icon(), 15.0, x + d / 2.0, y + d / 2.0, if confirm { FG } else { MUTED });
        p.region(x, y, d, d, PanelHit::Power(*pw));
    }
    y += d;
    if let Some(pw) = ui.confirm {
        p.centered(r, pw.confirm_text(), 11.0, WIDTH / 2.0, y + 14.0, RED);
        y += 22.0;
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

/// Dòng trạng thái ở cuối bảng: việc đang làm, hoặc kết quả việc vừa làm.
fn status_line(p: &mut Painter, r: &mut Renderer, sys: &System, y: &mut f32) {
    let line = match (&sys.busy, &sys.message) {
        (Some(busy), _) => Some((busy.clone(), MUTED)),
        (None, Some((text, error))) => Some((text.clone(), if *error { RED } else { ACCENT })),
        _ => None,
    };
    if let Some((text, color)) = line {
        let text = fit(p, r, &text, 11.0, WIDTH - 2.0 * PAD);
        p.centered(r, &text, 11.0, WIDTH / 2.0, *y + 16.0, color);
        *y += 26.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn tile(
    p: &mut Painter,
    r: &mut Renderer,
    b: &mut Renderer,
    x: f32,
    y: f32,
    w: f32,
    icon: &str,
    title: &str,
    sub: &str,
    on: bool,
    available: bool,
    toggle: PanelHit,
    open: PanelHit,
) {
    let h = 58.0;
    let bg = if available && (p.hovered(open) || p.hovered(toggle)) { TILE_HOVER } else { TILE };
    p.rect(x, y, w, h, 12.0, bg);
    let d = 34.0;
    let (cx, cy) = (x + 12.0 + d / 2.0, y + h / 2.0);
    let circle = if on { ACCENT } else if p.hovered(toggle) { [0x48, 0x48, 0x48] } else { [0x3d, 0x3d, 0x3d] };
    p.rect(cx - d / 2.0, cy - d / 2.0, d, d, d / 2.0, circle);
    let icon_color = match (on, available) {
        (true, _) => ON_ACCENT,
        (false, true) => FG,
        (false, false) => DIM,
    };
    p.centered(r, icon, 15.0, cx, cy, icon_color);
    let tx = x + 12.0 + d + 10.0;
    let max = w - (tx - x) - 20.0;
    let base = p.mid(b, 13.0, y + 22.0);
    let t = fit(p, b, title, 13.0, max);
    p.text(b, &t, 13.0, tx, base, if available { FG } else { DIM });
    let base = p.mid(r, 11.0, y + 39.0);
    let s = fit(p, r, sub, 11.0, max);
    p.text(r, &s, 11.0, tx, base, MUTED);
    if available {
        p.centered(r, I_RIGHT, 9.0, x + w - 14.0, cy, DIM);
        p.region(x + 6.0, y + 6.0, d + 12.0, h - 12.0, toggle);
        p.region(x, y, w, h, open);
    }
}

#[allow(clippy::too_many_arguments)]
/// Chiều cao ô "đang phát".
const MEDIA_H: f32 = 64.0;

/// Ô "đang phát": ảnh bìa, tên bài, "ca sĩ · app", nút bài trước / phát-dừng / bài sau.
fn media_card(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, y: f32, pl: &Player) {
    let (x, w) = (PAD, WIDTH - 2.0 * PAD);
    p.rect(x, y, w, MEDIA_H, 12.0, TILE);
    let art = 44.0;
    let (ax, ay) = (x + 10.0, y + (MEDIA_H - art) / 2.0);
    match &pl.art {
        Some(icon) => p.image(icon, ax, ay, art, 8.0, TILE),
        None => {
            p.rect(ax, ay, art, art, 8.0, TRACK);
            p.centered(r, "\u{f001}", 18.0, ax + art / 2.0, ay + art / 2.0, MUTED);
        }
    }
    // Nút, từ phải sang trái.
    let d = 30.0;
    let cy = y + MEDIA_H / 2.0;
    let next_x = x + w - 10.0 - d;
    let play_x = next_x - d - 4.0;
    let prev_x = play_x - d - 4.0;
    let playing = pl.status == Playback::Playing;
    let can_toggle = if playing { pl.can_pause } else { pl.can_play };
    let button = |p: &mut Painter, r: &mut Renderer, bx: f32, icon: &str, enabled: bool, main: bool, hit: PanelHit| {
        let hover = enabled && p.hovered(hit);
        let (bg, fg) = match (main, enabled) {
            (true, true) => (Some(ACCENT), ON_ACCENT),
            (true, false) => (Some(TRACK), DIM),
            (false, true) => (hover.then_some(TILE_HOVER), FG),
            (false, false) => (None, DIM),
        };
        if let Some(bg) = bg {
            p.rect(bx, cy - d / 2.0, d, d, d / 2.0, bg);
        }
        p.centered(r, icon, if main { 13.0 } else { 14.0 }, bx + d / 2.0, cy, fg);
        if enabled {
            p.region(bx, cy - d / 2.0, d, d, hit);
        }
    };
    button(p, r, prev_x, I_PREV, pl.can_prev, false, PanelHit::MediaPrev);
    button(p, r, play_x, if playing { I_PAUSE } else { I_PLAY }, can_toggle, true, PanelHit::MediaPlayPause);
    button(p, r, next_x, I_NEXT, pl.can_next, false, PanelHit::MediaNext);
    // Tên bài và "ca sĩ · app".
    let tx = ax + art + 12.0;
    let max = prev_x - 8.0 - tx;
    let name = pl.display_name();
    let (title, sub) = if pl.title.is_empty() {
        (name, pl.artist.clone())
    } else {
        let sub = [pl.artist.as_str(), name.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        (pl.title.clone(), sub)
    };
    let title = fit(p, b, &title, 13.0, max);
    let base = p.mid(b, 13.0, if sub.is_empty() { cy } else { cy - 9.0 });
    p.text(b, &title, 13.0, tx, base, FG);
    if !sub.is_empty() {
        let sub = fit(p, r, &sub, 12.0, max);
        let base = p.mid(r, 12.0, cy + 10.0);
        p.text(r, &sub, 12.0, tx, base, MUTED);
    }
}

fn slider(p: &mut Painter, r: &mut Renderer, y: f32, icon: &str, value: f32, muted: bool, icon_hit: Option<PanelHit>, hit: PanelHit) {
    let cy = y + 16.0;
    let icon_color = if icon_hit.is_some_and(|h| p.hovered(h)) { FG } else { MUTED };
    p.centered(r, icon, 15.0, PAD + 10.0, cy, icon_color);
    if let Some(h) = icon_hit {
        p.region(PAD - 4.0, y, 30.0, 32.0, h);
    }
    let (x0, x1) = (PAD + 34.0, WIDTH - PAD - 46.0);
    let len = x1 - x0;
    p.rect(x0, cy - 3.0, len, 6.0, 3.0, TRACK);
    let fill = if muted { DIM } else { ACCENT };
    let v = value.clamp(0.0, 1.0);
    if v > 0.0 {
        p.rect(x0, cy - 3.0, (len * v).max(6.0), 6.0, 3.0, fill);
    }
    let knob = if p.hovered(hit) { 18.0 } else { 16.0 };
    p.rect(x0 + len * v - knob / 2.0, cy - knob / 2.0, knob, knob, knob / 2.0, FG);
    p.right(r, &format!("{}%", (value * 100.0).round() as i32), 12.0, WIDTH - PAD, cy, MUTED);
    p.region(x0 - SLIDER_INSET, y, len + 2.0 * SLIDER_INSET, 32.0, hit);
}

fn calendar(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, y: f32, ui: &Ui, today: NaiveDate) -> f32 {
    let (year, month) = shifted_month(today, ui.month);
    let title = format!("{} {year}", MONTHS[month as usize - 1]);
    let tw = p.measure(b, &title, 13.0);
    let title_color = if p.hovered(PanelHit::MonthToday) { ACCENT } else { FG };
    let base = p.mid(b, 13.0, y + 14.0);
    p.text(b, &title, 13.0, PAD + 2.0, base, title_color);
    if ui.month != 0 {
        p.region(PAD, y, tw + 8.0, 28.0, PanelHit::MonthToday);
    }
    for (hit, icon, x) in [(PanelHit::MonthPrev, I_LEFT, WIDTH - PAD - 62.0), (PanelHit::MonthNext, I_RIGHT, WIDTH - PAD - 28.0)] {
        if p.hovered(hit) {
            p.rect(x, y, 28.0, 28.0, 14.0, TILE_HOVER);
        }
        p.centered(r, icon, 11.0, x + 14.0, y + 14.0, MUTED);
        p.region(x, y, 28.0, 28.0, hit);
    }
    let y = y + 34.0;
    let cw = (WIDTH - 2.0 * PAD) / 7.0;
    for (i, name) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        p.centered(r, name, 11.0, PAD + cw * (i as f32 + 0.5), y + 9.0, DIM);
    }
    let y = y + 24.0;
    let ch = 30.0;
    for (i, (date, inside)) in month_grid(year, month).iter().enumerate() {
        let (row, col) = (i / 7, i % 7);
        let cx = PAD + cw * (col as f32 + 0.5);
        let cy = y + ch * (row as f32 + 0.5);
        let is_today = *date == today;
        if is_today {
            p.rect(cx - 13.0, cy - 13.0, 26.0, 26.0, 13.0, ACCENT);
        }
        let color = match (is_today, *inside) {
            (true, _) => ON_ACCENT,
            (false, true) => FG,
            (false, false) => DIM,
        };
        p.centered(r, &date.day().to_string(), 12.0, cx, cy, color);
    }
    y + ch * 6.0
}

/// Đầu trang con: nút quay lại, tên trang, nút tìm, công tắc.
fn header(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, title: &str, on: bool, scan_icon: &str, scanning: bool) -> f32 {
    let y = PAD - 2.0;
    if p.hovered(PanelHit::Back) {
        p.rect(PAD - 4.0, y, 32.0, 32.0, 16.0, TILE_HOVER);
    }
    p.centered(r, I_LEFT, 12.0, PAD + 12.0, y + 16.0, FG);
    p.region(PAD - 4.0, y, 32.0, 32.0, PanelHit::Back);
    let base = p.mid(b, 14.0, y + 16.0);
    p.text(b, title, 14.0, PAD + 34.0, base, FG);
    // Công tắc.
    let (sw, sh) = (40.0, 22.0);
    let sx = WIDTH - PAD - sw;
    let sy = y + 16.0 - sh / 2.0;
    p.rect(sx, sy, sw, sh, sh / 2.0, if on { ACCENT } else { [0x48, 0x48, 0x48] });
    let kx = if on { sx + sw - sh + 3.0 } else { sx + 3.0 };
    p.rect(kx, sy + 3.0, sh - 6.0, sh - 6.0, (sh - 6.0) / 2.0, FG);
    p.region(sx - 4.0, y, sw + 8.0, 32.0, PanelHit::Switch);
    if on {
        let bx = sx - 40.0;
        if p.hovered(PanelHit::Scan) {
            p.rect(bx, y, 32.0, 32.0, 16.0, TILE_HOVER);
        }
        p.centered(r, scan_icon, 13.0, bx + 16.0, y + 16.0, if scanning { ACCENT } else { MUTED });
        p.region(bx, y, 32.0, 32.0, PanelHit::Scan);
    }
    y + 32.0 + 10.0
}

/// Mục "Background apps": lưới hai cột, mỗi ô một app (biểu tượng + tên).
fn tray_section(p: &mut Painter, r: &mut Renderer, y: f32, tray: &[TrayItem]) -> f32 {
    let base = p.mid(r, 11.0, y + 8.0);
    p.text(r, "Background apps", 11.0, PAD + 2.0, base, DIM);
    let mut y = y + 22.0;
    let cw = (WIDTH - 2.0 * PAD - 8.0) / 2.0;
    let ch = 36.0;
    for (i, item) in tray.iter().enumerate() {
        let (col, row) = (i % 2, i / 2);
        let x = PAD + col as f32 * (cw + 8.0);
        let cy = y + row as f32 * (ch + 8.0);
        let hit = PanelHit::TrayItem(i);
        p.rect(x, cy, cw, ch, 10.0, if p.hovered(hit) { TILE_HOVER } else { TILE });
        let k = p.k;
        if let Some(icon) = &item.icon {
            traymodel::draw_icon(p.c, icon, ((x + 10.0) * k).round() as i32, ((cy + 9.0) * k).round() as i32, (18.0 * k).round() as u32);
        }
        let name = fit(p, r, item.name(), 12.0, cw - 44.0 - 10.0);
        let base = p.mid(r, 12.0, cy + ch / 2.0);
        p.text(r, &name, 12.0, x + 36.0, base, if item.status == Status::Passive { MUTED } else { FG });
        if item.status == Status::NeedsAttention {
            p.rect(x + cw - 14.0, cy + ch / 2.0 - 3.0, 6.0, 6.0, 3.0, ACCENT);
        }
        p.region(x, cy, cw, ch, hit);
    }
    y += tray.len().div_ceil(2) as f32 * (ch + 8.0) - 8.0;
    y + 6.0
}

/// Trang menu của một app trong khay.
fn tray_page(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, tray: &[TrayItem], menu: Option<&[MenuItem]>, ui: &Ui) -> f32 {
    let item = ui.tray_key.as_ref().and_then(|k| tray.iter().find(|t| t.key == *k));
    let title = item.map_or("App", |t| t.name());
    // Đầu trang: nút quay lại, biểu tượng và tên app.
    let y = PAD - 2.0;
    if p.hovered(PanelHit::Back) {
        p.rect(PAD - 4.0, y, 32.0, 32.0, 16.0, TILE_HOVER);
    }
    p.centered(r, I_LEFT, 12.0, PAD + 12.0, y + 16.0, FG);
    p.region(PAD - 4.0, y, 32.0, 32.0, PanelHit::Back);
    let mut tx = PAD + 34.0;
    if let Some(icon) = item.and_then(|t| t.icon.as_ref()) {
        let k = p.k;
        traymodel::draw_icon(p.c, icon, (tx * k).round() as i32, ((y + 6.0) * k).round() as i32, (20.0 * k).round() as u32);
        tx += 28.0;
    }
    let name = fit(p, b, title, 14.0, WIDTH - PAD - tx);
    let base = p.mid(b, 14.0, y + 16.0);
    p.text(b, &name, 14.0, tx, base, FG);
    let mut y = y + 42.0;

    let Some(menu) = menu else {
        p.centered(r, "Loading menu…", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    };
    let items: Vec<&MenuItem> = submenu(menu, &ui.menu_path).iter().filter(|m| m.visible).collect();
    if items.iter().all(|m| m.separator) {
        p.centered(r, "This app has no menu", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    }
    for m in items {
        if m.separator {
            p.separator(y + 4.0);
            y += 9.0;
            continue;
        }
        let h = 34.0;
        let hit = PanelHit::MenuItem(m.id);
        if m.enabled && p.hovered(hit) {
            p.rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, 8.0, TILE);
        }
        let cy = y + h / 2.0;
        let color = if m.enabled { FG } else { DIM };
        match m.toggle {
            Toggle::Check(true) => p.centered(r, I_CHECK, 11.0, PAD + 8.0, cy, ACCENT),
            Toggle::Radio(on) => p.centered(r, if on { "\u{f192}" } else { "\u{f10c}" }, 11.0, PAD + 8.0, cy, if on { ACCENT } else { DIM }),
            _ => {}
        }
        let has_children = !m.children.is_empty();
        let label = fit(p, r, &m.label, 13.0, WIDTH - 2.0 * PAD - 28.0 - if has_children { 20.0 } else { 0.0 });
        let base = p.mid(r, 13.0, cy);
        p.text(r, &label, 13.0, PAD + 24.0, base, color);
        if has_children {
            p.centered(r, I_RIGHT, 9.0, WIDTH - PAD - 8.0, cy, DIM);
        }
        if m.enabled {
            p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
        }
        y += h;
    }
    y + PAD
}

fn wifi_page(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, sys: &System, ui: &Ui) -> f32 {
    let Some(wifi) = &sys.wifi else {
        let mut y = header(p, r, b, "Wi-Fi", false, I_REFRESH, false);
        p.centered(r, "No Wi-Fi adapter (or NetworkManager is missing)", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Wi-Fi", wifi.enabled, I_REFRESH, false);
    if !wifi.enabled {
        p.centered(r, "Wi-Fi is off", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else if wifi.networks.is_empty() {
        p.centered(r, "No networks found", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else {
        for (i, net) in wifi.networks.iter().take(10).enumerate() {
            y = network_row(p, r, b, y, i, net, ui);
        }
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

fn network_row(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, net: &Network, ui: &Ui) -> f32 {
    let h = 40.0;
    let hit = PanelHit::Network(i);
    let asking = ui.password.as_ref().is_some_and(|(ssid, _)| *ssid == net.ssid);
    if p.hovered(hit) || asking {
        p.rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, if asking { h + 46.0 } else { h }, 10.0, TILE);
    }
    let cy = y + h / 2.0;
    p.centered(r, wifi_icon(net.signal), 15.0, PAD + 10.0, cy, if net.active { ACCENT } else { FG });
    let mut right = WIDTH - PAD - 2.0;
    if net.active {
        let w = p.measure(r, I_CHECK, 12.0);
        p.right(r, I_CHECK, 12.0, right, cy, ACCENT);
        right -= w + 10.0;
    }
    if net.secure {
        let w = p.measure(r, I_LOCK, 11.0);
        p.right(r, I_LOCK, 11.0, right, cy, DIM);
        right -= w + 10.0;
    }
    let font: &mut Renderer = if net.active { &mut *b } else { &mut *r };
    let name = fit(p, font, &net.ssid, 13.0, right - (PAD + 30.0));
    let base = p.mid(font, 13.0, cy);
    p.text(font, &name, 13.0, PAD + 30.0, base, FG);
    p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
    let mut y = y + h;
    if let Some((_, typed)) = ui.password.as_ref().filter(|_| asking) {
        // Ô mật khẩu (chỉ hiện chấm) với nút Kết nối, Huỷ.
        let fx = PAD + 4.0;
        let bw = 64.0;
        let fw = WIDTH - 2.0 * PAD - 8.0 - 2.0 * (bw + 6.0);
        p.rect(fx, y, fw, 34.0, 8.0, FIELD);
        if *typed == 0 {
            let base = p.mid(r, 12.0, y + 17.0);
            p.text(r, "Password", 12.0, fx + 10.0, base, DIM);
        } else {
            let n = (*typed).min(((fw - 30.0) / 11.0) as usize);
            for j in 0..n {
                p.rect(fx + 12.0 + j as f32 * 11.0, y + 13.0, 7.0, 7.0, 3.5, FG);
            }
        }
        // Con trỏ nhập.
        let caret_x = fx + 12.0 + (*typed).min(((fw - 30.0) / 11.0) as usize) as f32 * 11.0;
        p.rect(caret_x, y + 8.0, 1.5, 18.0, 0.0, ACCENT);
        let bx = fx + fw + 6.0;
        for (hit, label, bg, fg, x) in [
            (PanelHit::PasswordConnect, "Connect", ACCENT, ON_ACCENT, bx),
            (PanelHit::PasswordCancel, "Cancel", if p.hovered(PanelHit::PasswordCancel) { TILE_HOVER } else { [0x3a, 0x3a, 0x3a] }, FG, bx + bw + 6.0),
        ] {
            p.rect(x, y, bw, 34.0, 8.0, bg);
            p.centered(b, label, 12.0, x + bw / 2.0, y + 17.0, fg);
            p.region(x, y, bw, 34.0, hit);
        }
        y += 46.0;
    }
    y
}

fn bt_page(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, sys: &System, ui: &Ui) -> f32 {
    let _ = ui;
    let Some(bt) = &sys.bluetooth else {
        let mut y = header(p, r, b, "Bluetooth", false, I_SEARCH, false);
        p.centered(r, "No Bluetooth adapter", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Bluetooth", bt.powered, I_SEARCH, bt.scanning);
    if !bt.powered {
        p.centered(r, "Bluetooth is off", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else {
        let paired: Vec<(usize, &BtDevice)> = bt.devices.iter().enumerate().filter(|(_, d)| d.paired).collect();
        let fresh: Vec<(usize, &BtDevice)> = bt.devices.iter().enumerate().filter(|(_, d)| !d.paired).collect();
        if paired.is_empty() && fresh.is_empty() {
            let text = if bt.scanning { "Searching for devices…" } else { "No devices yet. Click the magnifier to search." };
            p.centered(r, text, 12.0, WIDTH / 2.0, y + 20.0, MUTED);
            y += 44.0;
        }
        for (title, list) in [("My devices", paired), ("New devices", fresh)] {
            if list.is_empty() {
                continue;
            }
            let base = p.mid(r, 11.0, y + 10.0);
            p.text(r, title, 11.0, PAD + 2.0, base, DIM);
            y += 22.0;
            for (i, d) in list {
                y = device_row(p, r, b, y, i, d);
            }
            y += 4.0;
        }
        if bt.scanning && !bt.devices.iter().all(|d| d.paired) {
            p.centered(r, "Searching for devices…", 11.0, WIDTH / 2.0, y + 10.0, MUTED);
            y += 22.0;
        }
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

fn device_row(p: &mut Painter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, d: &BtDevice) -> f32 {
    let h = 40.0;
    let hit = PanelHit::Device(i);
    if p.hovered(hit) {
        p.rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, 10.0, TILE);
    }
    let cy = y + h / 2.0;
    p.centered(r, device_icon(d), 15.0, PAD + 10.0, cy, if d.connected { ACCENT } else { FG });
    let state = match (d.paired, d.connected) {
        (_, true) => ("Connected", ACCENT),
        (true, false) => ("Not connected", DIM),
        (false, false) => ("Pair", MUTED),
    };
    let sw = p.measure(r, state.0, 11.0);
    p.right(r, state.0, 11.0, WIDTH - PAD - 2.0, cy, state.1);
    let font: &mut Renderer = if d.connected { &mut *b } else { &mut *r };
    let name = fit(p, font, &d.name, 13.0, WIDTH - PAD - 2.0 - sw - 12.0 - (PAD + 30.0));
    let base = p.mid(font, 13.0, cy);
    p.text(font, &name, 13.0, PAD + 30.0, base, FG);
    p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
    y + h
}

/// Ảnh RGB của bảng thành BGRA (Argb8888, đã nhân với độ trong suốt) có bo góc và viền 1 px.
pub fn to_argb_rounded(c: &Canvas, scale: f32) -> Vec<u8> {
    to_argb_rounded_r(c, scale, RADIUS)
}

/// Như `to_argb_rounded`, với bán kính bo góc `radius` (pixel logic).
pub fn to_argb_rounded_r(c: &Canvas, scale: f32, radius: f32) -> Vec<u8> {
    let (w, h) = (c.width as f32, c.height as f32);
    let r = radius * scale;
    let border = LINE;
    let bw = scale.round().max(1.0);
    let mut out = Vec::with_capacity(c.pixels.len() / 3 * 4);
    for (i, px) in c.pixels.chunks_exact(3).enumerate() {
        let (x, y) = ((i as u32 % c.width) as f32 + 0.5, (i as u32 / c.width) as f32 + 0.5);
        // Khoảng cách có dấu tới hình chữ nhật bo góc (âm là bên trong).
        let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
        let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        let alpha = (0.5 - d).clamp(0.0, 1.0);
        // Viền: dải `bw` pixel sát mép trong.
        let edge = ((d + bw) + 0.5).clamp(0.0, 1.0);
        let mut rgb = [0f32; 3];
        for ch in 0..3 {
            rgb[ch] = px[ch] as f32 * (1.0 - edge) + border[ch] as f32 * edge;
        }
        out.extend_from_slice(&[
            (rgb[2] * alpha).round() as u8,
            (rgb[1] * alpha).round() as u8,
            (rgb[0] * alpha).round() as u8,
            (alpha * 255.0).round() as u8,
        ]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_grid_starts_on_monday() {
        // 1/11/2026 là Chủ Nhật: lưới bắt đầu từ thứ Hai 26/10.
        let grid = month_grid(2026, 11);
        assert_eq!(grid.len(), 42);
        assert_eq!(grid[0], (NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(), false));
        assert_eq!(grid[6], (NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(), true));
        assert_eq!(grid.iter().filter(|(_, inside)| *inside).count(), 30);
    }

    #[test]
    fn shifting_months_crosses_years() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        assert_eq!(shifted_month(d, 0), (2026, 11));
        assert_eq!(shifted_month(d, 2), (2027, 1));
        assert_eq!(shifted_month(d, -11), (2025, 12));
    }

    #[test]
    fn regions_prefer_small_buttons() {
        let regions = [
            PRegion { x: 10.0, y: 10.0, w: 40.0, h: 40.0, hit: PanelHit::WifiToggle },
            PRegion { x: 0.0, y: 0.0, w: 160.0, h: 60.0, hit: PanelHit::WifiOpen },
        ];
        assert_eq!(hit_test(&regions, 20.0, 20.0), Some(PanelHit::WifiToggle));
        assert_eq!(hit_test(&regions, 100.0, 20.0), Some(PanelHit::WifiOpen));
        assert_eq!(hit_test(&regions, 200.0, 20.0), None);
        let track = PRegion { x: 40.0, y: 0.0, w: 216.0, h: 32.0, hit: PanelHit::Volume };
        assert_eq!(slider_value(&track, 48.0), 0.0);
        assert_eq!(slider_value(&track, 148.0), 0.5);
        assert_eq!(slider_value(&track, 500.0), 1.0);
    }
}
