//! Đo và đặt chữ. Toạ độ "logic" là pixel trước khi nhân tỉ lệ màn hình `k`.

use textrender::Renderer;

/// Bề rộng chữ (pixel logic).
pub fn measure(r: &mut Renderer, s: &str, size: f32, k: f32) -> f32 {
    r.measure(s, size * k) / k
}

/// Đường chân chữ (pixel logic) để chữ cỡ `size` nằm giữa theo chiều dọc quanh `cy`.
pub fn baseline(r: &Renderer, size: f32, cy: f32, k: f32) -> f32 {
    let lm = r.font().line_metrics(size * k);
    (cy * k + (lm.ascent - lm.descent) / 2.0) / k
}

/// Đường chân chữ tính thẳng bằng pixel thật (đã làm tròn) để chữ cỡ `size_px` nằm giữa quanh
/// `center_px`. Dùng khi cả hàng chữ phải thẳng hàng tới từng pixel (thanh bar, thanh tiêu đề).
pub fn baseline_px(r: &Renderer, size_px: f32, center_px: f32) -> f32 {
    let lm = r.font().line_metrics(size_px);
    (center_px + (lm.ascent - lm.descent) / 2.0).round()
}

/// Cắt bớt chữ cho vừa `max` (pixel logic): bỏ dần ký tự cuối, thêm "…".
pub fn fit(r: &mut Renderer, text: &str, size: f32, max: f32, k: f32) -> String {
    if measure(r, text, size, k) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.pop().is_some() {
        let s = chars.iter().collect::<String>() + "…";
        if measure(r, &s, size, k) <= max {
            return s;
        }
    }
    "…".into()
}

/// Như [`fit`], nhưng bỏ cả khoảng trắng trước dấu "…" ("tên bài …" thành "tên bài…").
pub fn fit_trimmed(r: &mut Renderer, text: &str, size: f32, max: f32, k: f32) -> String {
    if measure(r, text, size, k) <= max {
        return text.to_string();
    }
    let mut s = text.to_string();
    while s.pop().is_some() {
        let t = format!("{}…", s.trim_end());
        if measure(r, &t, size, k) <= max {
            return t;
        }
    }
    "…".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renderer() -> Option<Renderer> {
        let font = textrender::Font::find("DejaVuSans.ttf").or_else(|| textrender::Font::find("dejavu/DejaVuSans.ttf"))?;
        Some(Renderer::new(font, textrender::Settings::RECOMMENDED))
    }

    #[test]
    fn fit_shortens_with_ellipsis() {
        let Some(mut r) = renderer() else { return };
        let long = "Một tiêu đề rất dài để cắt bớt";
        assert_eq!(fit(&mut r, "ngắn", 12.0, 500.0, 1.0), "ngắn");
        let short = fit(&mut r, long, 12.0, 80.0, 2.0);
        assert!(short.ends_with('…') && measure(&mut r, &short, 12.0, 2.0) <= 80.0);
        let room = measure(&mut r, "ab …", 12.0, 1.0);
        let trimmed = fit_trimmed(&mut r, "ab cd", 12.0, room, 1.0);
        assert_eq!(trimmed, "ab…");
        assert_eq!(fit(&mut r, long, 12.0, 1.0, 1.0), "…");
    }
}
