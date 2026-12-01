//! Font ghi theo kiểu của Qt (`QFont::toString`), như dòng `font=` trong `kdeglobals` của KDE.
//!
//! Chuỗi gồm các trường cách nhau bằng dấu phẩy: `họ,cỡ point,cỡ pixel,kiểu gợi ý,độ đậm,nghiêng,…`.
//! - Qt 6 ghi từ 16 trường trở lên, độ đậm theo thang OpenType 100…900; trường 17 là tên kiểu (`Medium`).
//! - Qt 5 ghi 10 hoặc 11 trường, độ đậm theo thang cũ 0…99 (50 thường, 57 vừa, 75 đậm); trường 11 là
//!   tên kiểu.

use crate::{keyfile, xdg};

/// Một font đọc từ chuỗi của Qt.
#[derive(Clone, Debug, PartialEq)]
pub struct QtFont {
    pub family: String,
    /// Cỡ chữ theo point, `None` nếu font đặt cỡ theo pixel.
    pub point_size: Option<f32>,
    /// Độ đậm theo thang OpenType: 400 thường, 500 vừa (Medium), 700 đậm.
    pub weight: u16,
    pub italic: bool,
    /// Tên kiểu chữ (`Medium`, `Condensed Bold`…), nếu có.
    pub style_name: Option<String>,
}

impl QtFont {
    /// Đọc chuỗi `QFont::toString` của Qt 5 hoặc Qt 6, như `QFont::fromString`: chỉ có họ (và cỡ),
    /// hoặc đủ từ 10 trường trở lên. Sai dạng thì `None`.
    pub fn parse(s: &str) -> Option<Self> {
        let f: Vec<&str> = s.split(',').map(str::trim).collect();
        let family = strip_foundry(f[0]);
        if family.is_empty() || (3..10).contains(&f.len()) {
            return None;
        }
        let point_size = f.get(1).and_then(|p| p.parse::<f32>().ok()).filter(|p| *p > 0.0);
        if f.len() < 10 {
            return Some(Self { family: family.into(), point_size, weight: 400, italic: false, style_name: None });
        }
        let raw: i32 = f[4].parse().ok()?;
        let weight = if f.len() >= 16 { raw.clamp(1, 1000) as u16 } else { legacy_weight(raw) };
        let style_at = if f.len() >= 16 { 16 } else { 10 };
        let style_name = f.get(style_at).filter(|s| !s.is_empty()).map(|s| s.to_string());
        Some(Self { family: family.into(), point_size, weight, italic: f[5] != "0", style_name })
    }
}

/// Bỏ tên hãng font Qt có thể ghi kèm sau họ: `Noto Sans [GOOG]` thành `Noto Sans`.
fn strip_foundry(family: &str) -> &str {
    match family.rfind(" [") {
        Some(i) if family.ends_with(']') => family[..i].trim_end(),
        _ => family,
    }
}

/// Độ đậm thang cũ của Qt 5 (0…99) sang thang OpenType, lấy mốc gần nhất như Qt 6 làm.
fn legacy_weight(w: i32) -> u16 {
    const MAP: [(i32, u16); 9] = [(0, 100), (12, 200), (25, 300), (50, 400), (57, 500), (63, 600), (75, 700), (81, 800), (87, 900)];
    let w = w.clamp(0, 99);
    MAP.iter().min_by_key(|(old, _)| (old - w).abs()).map_or(400, |&(_, new)| new)
}

/// Font chung đã chọn trong KDE (System Settings → Text & Fonts → General) trong nội dung một file
/// `kdeglobals`: dòng `font=` của nhóm `[General]`.
pub fn from_kdeglobals(text: &str) -> Option<QtFont> {
    keyfile::get(text, "General", "font").and_then(QtFont::parse)
}

/// Font chung của KDE, tìm như KDE: `kdeglobals` trong `~/.config` trước, rồi trong từng thư mục của
/// `$XDG_CONFIG_DIRS` (mặc định của giao diện KDE, của distro). `None` nếu chưa ai đặt.
pub fn kde_general() -> Option<QtFont> {
    xdg::config_home()
        .into_iter()
        .chain(xdg::config_dirs())
        .find_map(|dir| std::fs::read_to_string(dir.join("kdeglobals")).ok().and_then(|t| from_kdeglobals(&t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qt6_font_from_kde() {
        let f = QtFont::parse("Noto Sans,12,-1,5,500,0,0,0,0,0,0,0,0,0,0,1,Medium,0,0").unwrap();
        assert_eq!(
            f,
            QtFont { family: "Noto Sans".into(), point_size: Some(12.0), weight: 500, italic: false, style_name: Some("Medium".into()) }
        );
        let plain = QtFont::parse("Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1").unwrap();
        assert_eq!((plain.weight, plain.style_name), (400, None));
        let italic = QtFont::parse("Inter,-1,14,5,700,1,0,0,0,0,0,0,0,0,0,1").unwrap();
        assert_eq!((italic.point_size, italic.weight, italic.italic), (None, 700, true), "cỡ theo pixel");
    }

    #[test]
    fn qt5_font_uses_old_weight_scale() {
        let w = |s: &str| QtFont::parse(s).unwrap().weight;
        assert_eq!(w("Noto Sans,10,-1,5,50,0,0,0,0,0"), 400);
        assert_eq!(w("Noto Sans,10,-1,5,57,0,0,0,0,0,Medium"), 500);
        assert_eq!(w("Noto Sans,10,-1,5,63,0,0,0,0,0"), 600);
        assert_eq!(w("Noto Sans,10,-1,5,75,0,0,0,0,0"), 700);
        assert_eq!(w("Noto Sans,10,-1,5,99,0,0,0,0,0"), 900);
        assert_eq!(QtFont::parse("Noto Sans,10,-1,5,57,0,0,0,0,0,Medium").unwrap().style_name.as_deref(), Some("Medium"));
    }

    #[test]
    fn short_and_broken_strings() {
        let only = QtFont::parse("Noto Sans [GOOG],11").unwrap();
        assert_eq!((only.family.as_str(), only.point_size, only.weight), ("Noto Sans", Some(11.0), 400));
        assert_eq!(QtFont::parse(""), None);
        assert_eq!(QtFont::parse(",12,-1,5,400,0,0,0,0,0"), None, "thiếu họ font");
        assert_eq!(QtFont::parse("Noto Sans,12,-1,5"), None, "thiếu trường");
        assert_eq!(QtFont::parse("Noto Sans,12,-1,5,đậm,0,0,0,0,0"), None);
    }

    #[test]
    fn general_font_of_kdeglobals() {
        let text = "[WM]\nfont=Sai,9\nactiveFont=Noto Sans,8,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\n[General]\nfixed=Hack,10\nfont=Noto Sans,12,-1,5,500,0,0,0,0,0,0,0,0,0,0,1,Medium\n";
        assert_eq!(from_kdeglobals(text).map(|f| (f.family, f.weight)), Some(("Noto Sans".into(), 500)));
        assert_eq!(from_kdeglobals("[General]\nColorScheme=BreezeDark\n"), None, "KDE chưa đặt font");
    }
}
