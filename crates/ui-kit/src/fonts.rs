//! Nạp font giao diện, theo cùng một thứ tự cho thanh bar, màn khoá và thanh tiêu đề:
//!
//! 1. Google Sans (gói của distro cài kèm), biểu tượng lấy từ RobotoMono Nerd Font Propo;
//! 2. không có thì RobotoMono Nerd Font Propo (có sẵn biểu tượng);
//! 3. không có nữa thì một font đơn cách thường gặp (biểu tượng sẽ không hiện).

use textrender::{Font, Renderer, Settings};

pub const NERD_REGULAR: &str = "RobotoMonoNerdFontPropo-Regular.ttf";
pub const NERD_BOLD: &str = "RobotoMonoNerdFontPropo-Bold.ttf";
pub const NERD_LIGHT: &str = "RobotoMonoNerdFontPropo-Light.ttf";
/// Font đơn cách thường gặp trên Linux, thử theo thứ tự.
pub const MONO_FALLBACKS: [&str; 4] = ["DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf", "NotoSansMono-Regular.ttf", "LiberationMono-Regular.ttf"];

/// Font đã nạp lấy từ đâu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Google Sans.
    Ui,
    /// RobotoMono Nerd Font Propo.
    Nerd,
    /// Font đơn cách dự phòng.
    Fallback,
}

/// Hai kiểu chữ của một giao diện (thường + đậm, hoặc thường + mảnh).
pub struct Pair {
    pub first: Renderer,
    pub second: Renderer,
    pub source: Source,
}

/// Google Sans ở độ đậm `weights.0` và `weights.1`; không có thì RobotoMono Nerd Font Propo Regular
/// và file `nerd_second` (không có file đó thì Regular); không có nữa thì font dự phòng cho cả hai.
pub fn load_pair(weights: (f32, f32), nerd_second: &str) -> Option<Pair> {
    let s = Settings::RECOMMENDED;
    if let Some(ui) = textrender::UiFonts::find() {
        return Some(Pair { first: ui.renderer(weights.0, s), second: ui.renderer(weights.1, s), source: Source::Ui });
    }
    if let Some(regular) = Font::find(NERD_REGULAR) {
        let second = Font::find(nerd_second).unwrap_or_else(|| regular.clone());
        return Some(Pair { first: Renderer::new(regular, s), second: Renderer::new(second, s), source: Source::Nerd });
    }
    let fallback = MONO_FALLBACKS.iter().find_map(|f| Font::find(f))?;
    eprintln!("Không có RobotoMono Nerd Font Propo: dùng font dự phòng, biểu tượng sẽ không hiện.");
    Some(Pair { first: Renderer::new(fallback.clone(), s), second: Renderer::new(fallback, s), source: Source::Fallback })
}

/// Một kiểu chữ: Google Sans ở độ đậm `weight`, không có thì file đầu tiên tìm thấy trong `files`.
pub fn load_single(weight: f32, files: &[&str]) -> Option<Renderer> {
    let s = Settings::RECOMMENDED;
    if let Some(ui) = textrender::UiFonts::find() {
        return Some(ui.renderer(weight, s));
    }
    files.iter().find_map(|f| Font::find(f)).map(|font| Renderer::new(font, s))
}
