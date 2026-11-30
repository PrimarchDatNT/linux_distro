//! Vẽ thanh tiêu đề cho cửa sổ tự do ở Desktop 3 bằng CPU (textrender): tên cửa sổ bên trái,
//! nút thu nhỏ / phóng to / đóng bên phải, màu theo bảng Materia Manjaro như thanh bar.
//!
//! Không phụ thuộc Smithay, nên xuất được ảnh xem trước trên mọi máy:
//! `cargo run -p compositor -- --preview-titlebar anh.png` (trên máy không phải Linux).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use textrender::{Canvas, Font, Renderer, Rgb, Settings};

/// Chiều cao thanh tiêu đề, pixel logic (gọn như Breeze của KDE ở cỡ chữ thường).
pub const TITLE_H: i32 = 24;
/// Bề rộng mỗi nút.
pub const BUTTON_W: i32 = 32;

const BG: Rgb = [0x2d, 0x2d, 0x2d];
const BG_UNFOCUSED: Rgb = [0x23, 0x23, 0x23];
const HOVER: Rgb = [0x3c, 0x3c, 0x3c];
const PRESSED: Rgb = [0x46, 0x46, 0x46];
const FG: Rgb = [0xed, 0xf0, 0xf5];
const MUTED: Rgb = [0xa0, 0xaa, 0xab];
const DIM: Rgb = [0x6a, 0x72, 0x73];
const RED: Rgb = [0xe6, 0x4e, 0x42];
const RED_PRESSED: Rgb = [0xc4, 0x3f, 0x35];

/// Biểu tượng Material Design trong Nerd Font: nét mảnh, hợp thanh tiêu đề.
const ICON_MINIMIZE: &str = "\u{f05b0}";
const ICON_MAXIMIZE: &str = "\u{f05af}";
const ICON_RESTORE: &str = "\u{f05b2}";
const ICON_CLOSE: &str = "\u{f05ad}";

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
    /// Google Sans cho tên cửa sổ (biểu tượng nút lấy từ RobotoMono Nerd Font Propo); chưa có thì
    /// RobotoMono Nerd Font Propo hoặc một font đơn cách thường gặp.
    pub fn load() -> Option<Self> {
        if let Some(ui) = textrender::UiFonts::find() {
            return Some(Self { regular: ui.renderer(400.0, Settings::RECOMMENDED) });
        }
        let font = ["RobotoMonoNerdFontPropo-Regular.ttf", "DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf", "NotoSansMono-Regular.ttf"]
            .iter()
            .find_map(|f| Font::find(f))?;
        Some(Self { regular: Renderer::new(font, Settings::RECOMMENDED) })
    }
}

/// Vẽ thanh tiêu đề ở tỉ lệ `scale`. Không có font thì chỉ có nền (vẫn kéo được, nút vẫn bấm được).
pub fn draw(fonts: Option<&mut Fonts>, spec: &Spec, scale: f32) -> Canvas {
    let w_px = ((spec.width as f32 * scale).round() as u32).max(1);
    let h_px = ((TITLE_H as f32 * scale).round() as u32).max(1);
    let mut canvas = Canvas::new(w_px, h_px, if spec.focused { BG } else { BG_UNFOCUSED });
    let k = scale;

    // Nền của nút đang rê chuột hoặc đang bấm.
    for (i, b) in BUTTONS.iter().enumerate() {
        let x0 = spec.width - (i as i32 + 1) * BUTTON_W;
        let bg = match (*b, spec.pressed == Some(*b), spec.hover == Some(*b)) {
            (Button::Close, true, _) => Some(RED_PRESSED),
            (Button::Close, false, true) => Some(RED),
            (_, true, _) => Some(PRESSED),
            (_, false, true) => Some(HOVER),
            _ => None,
        };
        if let Some(bg) = bg {
            canvas.fill_rect((x0 as f32 * k).round() as i32, 0, (BUTTON_W as f32 * k).round() as u32, h_px, bg);
        }
    }

    let Some(fonts) = fonts else { return canvas };
    let r = &mut fonts.regular;
    let baseline = |r: &Renderer, size: f32| {
        let lm = r.font().line_metrics(size * k);
        ((TITLE_H as f32 * k) / 2.0 + (lm.ascent - lm.descent) / 2.0).round()
    };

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
        let mut title = spec.title.clone();
        if r.measure(&title, size * k) > room {
            let mut chars: Vec<char> = title.chars().collect();
            loop {
                chars.pop();
                title = chars.iter().collect::<String>() + "…";
                if chars.is_empty() || r.measure(&title, size * k) <= room {
                    break;
                }
            }
        }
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
