//! Vẽ màn khoá lên một ảnh bằng CPU. Dùng chung cho bản chạy thật và bản xem trước PNG. Toạ độ
//! trong file này tính bằng pixel logic, nhân `scale` khi vẽ.
//!
//! Bố cục: đồng hồ lớn và ngày ở giữa, bên dưới là tên người dùng, ô mật khẩu (mỗi ký tự một
//! chấm, không bao giờ vẽ chữ thật), dòng trạng thái. Màu theo bảng Materia Manjaro như thanh bar.

use textrender::{Canvas, Renderer};
use ui_kit::Painter;
use ui_kit::fonts;
use ui_kit::palette::{ACCENT, FG, LOCK_DIM as DIM, MUTED, PAGE, RAISE, RED, YELLOW};

const ICON_LOCK: &str = ui_kit::lucide::LOCK;
const ICON_USER: &str = ui_kit::lucide::USER;

const FIELD_W: f32 = 300.0;
const FIELD_H: f32 = 44.0;
const DOT: f32 = 8.0;
const DOT_PITCH: f32 = 14.0;

/// Trạng thái ô mật khẩu.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Chưa gõ gì.
    Idle,
    Typing,
    /// Đang kiểm tra (khi sai, PAM cố ý chờ vài giây).
    Checking,
    /// Không mở được, lần thứ `attempts`, kèm lý do.
    Wrong { attempts: u32, message: String },
}

/// Những gì cần để vẽ một khung hình.
pub struct View<'a> {
    pub time: &'a str,
    pub date: &'a str,
    pub user: &'a str,
    /// Số ký tự đã gõ. Bản thân mật khẩu không bao giờ đi vào phần vẽ.
    pub typed: usize,
    pub status: &'a Status,
    pub caps_lock: bool,
}

pub struct Fonts {
    light: Renderer,
    regular: Renderer,
    /// Font đơn cách (chữ số và dấu ":" rộng bằng nhau): đồng hồ cần khép dấu ":" lại.
    mono: bool,
}

impl Fonts {
    /// Font chung đã chọn trong KDE, không thì Google Sans (biểu tượng lấy từ font Lucide; đồng hồ
    /// lớn dùng luôn độ đậm của chữ thường); chưa có thì RobotoMono Nerd Font Propo, không có nữa thì
    /// một font đơn cách thường gặp.
    pub fn load() -> Option<Self> {
        let pair = fonts::load_pair((400.0, 400.0), fonts::NERD_LIGHT)?;
        Some(Self { light: pair.second, regular: pair.first, mono: pair.source.monospaced() })
    }
}

/// Đồng hồ lớn. Font đơn cách cho dấu ":" rộng bằng một chữ số nên trông thưa; khép ô của nó lại
/// còn khoảng một nửa cho hai bên cân (font tỉ lệ như Google Sans thì giữ nguyên).
fn draw_clock(p: &mut Painter, r: &mut Renderer, time: &str, size: f32, cx: f32, baseline: f32, mono: bool) {
    let Some((hh, mm)) = time.split_once(':') else {
        p.centered_at(r, time, size, cx, baseline, FG);
        return;
    };
    let (hh_w, colon_w, mm_w) = (p.measure(r, hh, size), p.measure(r, ":", size), p.measure(r, mm, size));
    let cell = if mono { colon_w * 0.55 } else { colon_w };
    let x = cx - (hh_w + cell + mm_w) / 2.0;
    p.text(r, hh, size, x, baseline, FG);
    p.text(r, ":", size, x + hh_w - (colon_w - cell) / 2.0, baseline, FG);
    p.text(r, mm, size, x + hh_w + cell, baseline, FG);
}

/// Vẽ màn khoá rộng `width` × cao `height` pixel logic ở tỉ lệ `scale`.
pub fn draw(fonts: &mut Fonts, v: &View, width: u32, height: u32, scale: f32) -> Canvas {
    let w_px = (width as f32 * scale).round() as u32;
    let h_px = (height as f32 * scale).round() as u32;
    let mut canvas = Canvas::new(w_px, h_px, PAGE);
    let mut p = Painter::new(&mut canvas, scale);
    let Fonts { light, regular, mono } = fonts;
    let (w, h) = (width as f32, height as f32);
    let cx = w / 2.0;

    // Khối giữa cao chừng 270 px, đặt lệch lên trên một chút cho cân mắt.
    let top = (h / 2.0 - 165.0).max(24.0);
    let clock_base = top + 64.0;
    draw_clock(&mut p, light, v.time, 88.0, cx, clock_base, *mono);
    let date_base = clock_base + 36.0;
    p.centered_at(regular, v.date, 15.0, cx, date_base, MUTED);

    // Tên người dùng.
    let user_base = date_base + 66.0;
    let icon_w = p.measure(regular, ICON_USER, 13.0);
    let name_w = p.measure(regular, v.user, 14.0);
    let ux = cx - (icon_w + 8.0 + name_w) / 2.0;
    p.text(regular, ICON_USER, 13.0, ux, user_base, DIM);
    p.text(regular, v.user, 14.0, ux + icon_w + 8.0, user_base, FG);

    // Ô mật khẩu.
    let fx = cx - FIELD_W / 2.0;
    let fy = user_base + 16.0;
    p.round_rect(fx, fy, FIELD_W, FIELD_H, 10.0, RAISE);
    let icon_base = p.mid(regular, 14.0, fy + FIELD_H / 2.0);
    p.text(regular, ICON_LOCK, 14.0, fx + 16.0, icon_base, DIM);
    let checking = matches!(v.status, Status::Checking);
    if v.typed == 0 && !checking {
        let base = p.mid(regular, 13.0, fy + FIELD_H / 2.0);
        p.centered_at(regular, "Password", 13.0, cx, base, DIM);
    } else {
        let room = ((FIELD_W - 2.0 * 44.0 + (DOT_PITCH - DOT)) / DOT_PITCH).floor() as usize;
        let n = v.typed.min(room).max(1);
        let total = n as f32 * DOT_PITCH - (DOT_PITCH - DOT);
        let color = if checking { DIM } else { FG };
        let dy = fy + (FIELD_H - DOT) / 2.0;
        for i in 0..n {
            p.round_rect(cx - total / 2.0 + i as f32 * DOT_PITCH, dy, DOT, DOT, DOT / 2.0, color);
        }
    }
    // Vạch dưới ô: xanh khi đang gõ, đỏ khi sai, xám khi đang kiểm tra.
    let line = match v.status {
        Status::Idle => None,
        Status::Typing => Some(ACCENT),
        Status::Checking => Some(DIM),
        Status::Wrong { .. } => Some(RED),
    };
    if let Some(color) = line {
        p.round_rect(fx + 10.0, fy + FIELD_H - 2.0, FIELD_W - 20.0, 2.0, 1.0, color);
    }

    // Dòng trạng thái.
    let mut base = fy + FIELD_H + 28.0;
    let status = match v.status {
        Status::Checking => Some(("Checking…".to_string(), MUTED)),
        Status::Wrong { attempts, message } if *attempts > 1 => Some((format!("{message} · attempt {attempts}"), RED)),
        Status::Wrong { message, .. } => Some((message.clone(), RED)),
        _ => None,
    };
    if let Some((text, color)) = status {
        p.centered_at(regular, &text, 13.0, cx, base, color);
        base += 22.0;
    }
    if v.caps_lock {
        p.centered_at(regular, "Caps Lock is on", 13.0, cx, base, YELLOW);
    }

    p.centered_at(regular, "Enter to unlock · Esc to clear", 12.0, cx, h - 32.0, DIM);
    canvas
}
