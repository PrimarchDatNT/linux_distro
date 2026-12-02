//! Vẽ thanh tiêu đề cho cửa sổ tự do ở Desktop 3 bằng CPU (textrender): tên cửa sổ bên trái,
//! nút thu nhỏ / phóng to / đóng bên phải, màu theo bảng Materia Manjaro như thanh bar.
//!
//! Không phụ thuộc Smithay, nên xuất được ảnh xem trước trên mọi máy:
//! `cargo run -p compositor -- --preview-titlebar anh.png` (trên máy không phải Linux).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use textrender::{Canvas, Renderer};
use ui_kit::fonts::{NERD_REGULAR, load_single};
use ui_kit::palette::{DIM, FG, MUTED, RED, RED_PRESSED, SURFACE, TITLE_HOVER, TITLE_PRESSED, TITLEBAR};
use ui_kit::text;

/// Chiều cao thanh tiêu đề, pixel logic (gọn như Breeze của KDE ở cỡ chữ thường).
pub const TITLE_H: i32 = 24;
/// Bề rộng mỗi nút.
pub const BUTTON_W: i32 = 32;

/// Biểu tượng Lucide (font `lucide.ttf`): nét mảnh, hợp thanh tiêu đề.
const ICON_MINIMIZE: &str = ui_kit::lucide::MINUS;
const ICON_MAXIMIZE: &str = ui_kit::lucide::SQUARE;
const ICON_RESTORE: &str = ui_kit::lucide::COPY;
const ICON_CLOSE: &str = ui_kit::lucide::X;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Các nút từ phải sang trái.
const BUTTONS: [Button; 3] = [Button::Close, Button::Maximize, Button::Minimize];

/// Những gì cần để vẽ một thanh tiêu đề. Giống nhau thì ảnh giống nhau (dùng lại ảnh cũ).
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub title: String,
    /// Bề rộng, pixel logic.
    pub width: i32,
    pub focused: bool,
    pub maximized: bool,
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
}

/// Nút dưới con trỏ, với `x` tính từ mép trái thanh tiêu đề rộng `width`.
pub fn button_at(width: i32, x: f64) -> Option<Button> {
    let from_right = width as f64 - x;
    if from_right < 0.0 {
        return None;
    }
    BUTTONS.get((from_right / BUTTON_W as f64) as usize).copied()
}

pub struct Fonts {
    regular: Renderer,
}

impl Fonts {
    /// Font chung đã chọn trong KDE cho tên cửa sổ, chưa chọn thì Google Sans (biểu tượng nút lấy từ
    /// font Lucide); không có thì RobotoMono Nerd Font Propo hoặc một font đơn cách thường gặp.
    pub fn load() -> Option<Self> {
        let files = [NERD_REGULAR, "DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf", "NotoSansMono-Regular.ttf"];
        Some(Self { regular: load_single(400.0, &files)? })
    }
}

/// Vẽ thanh tiêu đề ở tỉ lệ `scale`. Không có font thì chỉ có nền (vẫn kéo được, nút vẫn bấm được).
pub fn draw(fonts: Option<&mut Fonts>, spec: &Spec, scale: f32) -> Canvas {
    let w_px = ((spec.width as f32 * scale).round() as u32).max(1);
    let h_px = ((TITLE_H as f32 * scale).round() as u32).max(1);
    let mut canvas = Canvas::new(w_px, h_px, if spec.focused { TITLEBAR } else { SURFACE });
    let k = scale;

    // Nền của nút đang rê chuột hoặc đang bấm.
    for (i, b) in BUTTONS.iter().enumerate() {
        let x0 = spec.width - (i as i32 + 1) * BUTTON_W;
        let bg = match (*b, spec.pressed == Some(*b), spec.hover == Some(*b)) {
            (Button::Close, true, _) => Some(RED_PRESSED),
            (Button::Close, false, true) => Some(RED),
            (_, true, _) => Some(TITLE_PRESSED),
            (_, false, true) => Some(TITLE_HOVER),
            _ => None,
        };
        if let Some(bg) = bg {
            canvas.fill_rect((x0 as f32 * k).round() as i32, 0, (BUTTON_W as f32 * k).round() as u32, h_px, bg);
        }
    }

    let Some(fonts) = fonts else { return canvas };
    let r = &mut fonts.regular;
    // Chữ và biểu tượng nằm giữa thanh, đường chân chữ làm tròn theo pixel thật.
    let baseline = |r: &Renderer, size: f32| text::baseline_px(r, size * k, (TITLE_H as f32 * k) / 2.0);

    for (i, b) in BUTTONS.iter().enumerate() {
        let icon = match b {
            Button::Minimize => ICON_MINIMIZE,
            Button::Maximize if spec.maximized => ICON_RESTORE,
            Button::Maximize => ICON_MAXIMIZE,
            Button::Close => ICON_CLOSE,
        };
        let active = spec.hover == Some(*b) || spec.pressed == Some(*b);
        let color = match (active, spec.focused) {
            (true, _) => FG,
            (false, true) => MUTED,
            (false, false) => DIM,
        };
        let size = 13.0;
        let iw = r.measure(icon, size * k);
        let cx = (spec.width - i as i32 * BUTTON_W - BUTTON_W / 2) as f32 * k;
        canvas.draw_text_with(r, icon, size * k, (cx - iw / 2.0).round(), baseline(r, size), color);
    }

    // Tên cửa sổ, cắt bớt cho vừa chỗ còn lại.
    let size = 12.0;
    let room = (spec.width - 3 * BUTTON_W - 24) as f32 * k;
    if room > 0.0 && !spec.title.is_empty() {
        // Đo bằng pixel thật (tỉ lệ 1) để cắt đúng như chỗ còn lại trên màn hình.
        let title = text::fit(r, &spec.title, size * k, room, 1.0);
        let color = if spec.focused { FG } else { MUTED };
        canvas.draw_text_with(r, &title, size * k, (12.0 * k).round(), baseline(r, size), color);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_from_the_right() {
        assert_eq!(button_at(400, 399.0), Some(Button::Close));
        assert_eq!(button_at(400, 400.0 - 36.0 - 1.0), Some(Button::Maximize));
        assert_eq!(button_at(400, 400.0 - 72.0 - 1.0), Some(Button::Minimize));
        assert_eq!(button_at(400, 200.0), None);
        assert_eq!(button_at(400, 401.0), None);
    }
}
