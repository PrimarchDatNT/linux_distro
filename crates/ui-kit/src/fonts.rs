//! Nạp font giao diện, theo cùng một thứ tự cho thanh bar, màn khoá và thanh tiêu đề:
//!
//! 1. font chung đã chọn trong KDE (System Settings → Text & Fonts, dòng `font=` của `kdeglobals`),
//!    đúng họ và độ đậm như app KDE đang dùng (ví dụ Noto Sans Medium);
//! 2. chưa chọn font trong KDE (hoặc máy không có font đó) thì Google Sans (gói của distro cài kèm);
//! 3. không có thì RobotoMono Nerd Font Propo;
//! 4. không có nữa thì một font đơn cách thường gặp.
//!
//! Biểu tượng lấy từ font Lucide (gói của distro cài kèm), biểu tượng Lucide chưa có thì từ
//! RobotoMono Nerd Font Propo (xem [`textrender::IconFonts`]).
//!
//! Cỡ chữ vẫn theo thiết kế của từng giao diện, chỉ họ font và độ đậm theo KDE.
//!
//! Cách render chữ là [`Settings::from_env`]: như terminal của Zed (điểm con RGB), đổi được bằng
//! biến `TRE_TEXT_AA` (`rgb`, `bgr`, `gray`, `classic`).

use platform::qt_font;
use textrender::{Font, IconFonts, Renderer, Settings};

use crate::fontconfig;

pub const NERD_REGULAR: &str = "RobotoMonoNerdFontPropo-Regular.ttf";
pub const NERD_BOLD: &str = "RobotoMonoNerdFontPropo-Bold.ttf";
pub const NERD_LIGHT: &str = "RobotoMonoNerdFontPropo-Light.ttf";
/// Font đơn cách thường gặp trên Linux, thử theo thứ tự.
pub const MONO_FALLBACKS: [&str; 4] = ["DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf", "NotoSansMono-Regular.ttf", "LiberationMono-Regular.ttf"];

/// Font đã nạp lấy từ đâu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Font chung đã chọn trong KDE.
    Kde,
    /// Google Sans.
    Ui,
    /// RobotoMono Nerd Font Propo.
    Nerd,
    /// Font đơn cách dự phòng.
    Fallback,
}

impl Source {
    /// Font đơn cách (chữ số và dấu ":" rộng bằng nhau).
    pub fn monospaced(self) -> bool {
        matches!(self, Source::Nerd | Source::Fallback)
    }
}

/// Hai kiểu chữ của một giao diện (thường + đậm, hoặc thường + mảnh).
pub struct Pair {
    pub first: Renderer,
    pub second: Renderer,
    pub source: Source,
}

/// Font chung của KDE ở độ đậm `weights.0` và `weights.1` (400 là chữ thường, tức độ đậm đã chọn
/// trong KDE); chưa chọn thì Google Sans ở hai độ đậm đó; không có thì RobotoMono Nerd Font Propo
/// Regular và file `nerd_second` (không có file đó thì Regular); không có nữa thì font dự phòng cho cả hai.
pub fn load_pair(weights: (f32, f32), nerd_second: &str) -> Option<Pair> {
    let s = Settings::from_env();
    if let Some(kde) = KdeFont::find() {
        return Some(Pair { first: kde.renderer(weights.0, s), second: kde.renderer(weights.1, s), source: Source::Kde });
    }
    if let Some(ui) = textrender::UiFonts::find() {
        return Some(Pair { first: ui.renderer(weights.0, s), second: ui.renderer(weights.1, s), source: Source::Ui });
    }
    let icons = IconFonts::find();
    if let Some(regular) = Font::find(NERD_REGULAR) {
        let second = Font::find(nerd_second).unwrap_or_else(|| regular.clone());
        return Some(Pair { first: icons.attach(Renderer::new(regular, s)), second: icons.attach(Renderer::new(second, s)), source: Source::Nerd });
    }
    let fallback = MONO_FALLBACKS.iter().find_map(|f| Font::find(f))?;
    eprintln!("Không có RobotoMono Nerd Font Propo: dùng font dự phòng.");
    Some(Pair { first: icons.attach(Renderer::new(fallback.clone(), s)), second: icons.attach(Renderer::new(fallback, s)), source: Source::Fallback })
}

/// Một kiểu chữ: font chung của KDE (hoặc Google Sans) ở độ đậm `weight`, không có thì file đầu
/// tiên tìm thấy trong `files`.
pub fn load_single(weight: f32, files: &[&str]) -> Option<Renderer> {
    let s = Settings::from_env();
    if let Some(kde) = KdeFont::find() {
        return Some(kde.renderer(weight, s));
    }
    if let Some(ui) = textrender::UiFonts::find() {
        return Some(ui.renderer(weight, s));
    }
    files.iter().find_map(|f| Font::find(f)).map(|font| IconFonts::find().attach(Renderer::new(font, s)))
}

/// Font chung của KDE, đã tìm thấy file trên máy.
struct KdeFont {
    family: String,
    italic: bool,
    /// Độ đậm đã chọn trong KDE (thang OpenType), cho chữ thường.
    weight: f32,
    /// File font ở độ đậm `weight`.
    regular: Font,
    icons: IconFonts,
}

impl KdeFont {
    /// `None` nếu KDE chưa đặt font chung hoặc máy không có font đó.
    fn find() -> Option<Self> {
        let qt = qt_font::kde_general()?;
        let weight = f32::from(qt.weight);
        let regular = load(&qt.family, weight, qt.italic)?;
        Some(Self { family: qt.family, italic: qt.italic, weight, regular, icons: IconFonts::find() })
    }

    /// Bộ render ở độ đậm ghi trong code (`400` thường, `700` đậm), đổi theo KDE bằng [`kde_weight`].
    fn renderer(&self, weight: f32, settings: Settings) -> Renderer {
        let weight = kde_weight(weight, self.weight);
        let font = if weight == self.weight { None } else { load(&self.family, weight, self.italic) };
        self.icons.attach(Renderer::new(font.unwrap_or_else(|| self.regular.clone()), settings))
    }
}

/// Đọc file font của `family` ở độ đậm `weight`. Font biến thiên (một file cho mọi độ đậm) được đặt
/// trục `wght`; font thường mỗi độ đậm một file, fontconfig đã chọn đúng file.
fn load(family: &str, weight: f32, italic: bool) -> Option<Font> {
    let (path, index) = fontconfig::find(family, weight, italic)?;
    Some(Font::from_file(path, index).ok()??.with_variations(&[("wght", weight)]))
}

/// Độ đậm code xin (`400` thường, từ `500` trở lên là nhấn mạnh) đổi theo độ đậm `base` đã chọn
/// trong KDE: chữ thường dùng đúng `base`; chữ đậm giữ độ đậm xin nhưng không mảnh hơn `base`, như
/// Qt làm chữ đậm từ font Medium.
fn kde_weight(requested: f32, base: f32) -> f32 {
    if requested > 400.0 { requested.max(base) } else { base }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_follow_kde() {
        assert_eq!(kde_weight(400.0, 500.0), 500.0, "chữ thường theo Medium của KDE");
        assert_eq!(kde_weight(700.0, 500.0), 700.0);
        assert_eq!(kde_weight(400.0, 300.0), 300.0);
        assert_eq!(kde_weight(700.0, 800.0), 800.0, "chữ đậm không mảnh hơn chữ thường");
    }

    #[test]
    fn only_proportional_fonts_are_not_monospaced() {
        assert!(!Source::Kde.monospaced() && !Source::Ui.monospaced());
        assert!(Source::Nerd.monospaced() && Source::Fallback.monospaced());
    }
}
