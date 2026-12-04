//! Bảng màu Materia Manjaro (như Ghostty của distro). Mỗi màu một tên, dùng chung cho thanh bar,
//! trung tâm điều khiển, menu ứng dụng, bảng mức, màn khoá và thanh tiêu đề.
//!
//! Xếp từ tối tới sáng; tên nói màu dùng vào việc gì.

use textrender::Rgb;

/// Hình nền (và nền ảnh xem trước).
pub const WALLPAPER: Rgb = [0x1b, 0x1c, 0x1b];
/// Ô nhập chữ (tìm kiếm, mật khẩu Wi-Fi).
pub const FIELD: Rgb = [0x1b, 0x1b, 0x1b];
/// Nền thanh bar và màn khoá.
pub const PAGE: Rgb = [0x1d, 0x1d, 0x1d];
/// Nền các bảng nổi (trung tâm điều khiển, menu ứng dụng, bảng mức), thanh tiêu đề cửa sổ không chọn.
pub const SURFACE: Rgb = [0x23, 0x23, 0x23];
/// Dòng đang rê chuột trong menu ứng dụng.
pub const ROW_HOVER: Rgb = [0x2c, 0x2c, 0x2c];
/// Thanh tiêu đề cửa sổ đang chọn.
pub const TITLEBAR: Rgb = [0x2d, 0x2d, 0x2d];
/// Ô trong trung tâm điều khiển.
pub const TILE: Rgb = [0x2e, 0x2e, 0x2e];
/// Phần nổi lên: tab đang chọn, ô mật khẩu của màn khoá.
pub const RAISE: Rgb = [0x30, 0x30, 0x30];
/// Dòng đang chọn trong menu ứng dụng.
pub const SELECTED: Rgb = [0x34, 0x34, 0x34];
/// Nút, ô đang rê chuột.
pub const HOVER: Rgb = [0x38, 0x38, 0x38];
/// Đường kẻ, viền bảng, viền cửa sổ không chọn.
pub const LINE: Rgb = [0x3a, 0x3a, 0x3a];
/// Nút thanh tiêu đề đang rê chuột.
pub const TITLE_HOVER: Rgb = [0x3c, 0x3c, 0x3c];
/// Rãnh thanh trượt, ô ảnh trống.
pub const TRACK: Rgb = [0x3d, 0x3d, 0x3d];
/// Nút thanh tiêu đề đang bấm.
pub const TITLE_PRESSED: Rgb = [0x46, 0x46, 0x46];
/// Công tắc đang tắt, vòng bật/tắt đang rê chuột.
pub const CONTROL: Rgb = [0x48, 0x48, 0x48];
/// Chữ mờ (cửa sổ thu nhỏ, chú thích).
pub const DIM: Rgb = [0x6a, 0x72, 0x73];
/// Chữ mờ của màn khoá (sáng hơn một chút để đọc được trên nền tối toàn màn hình).
pub const LOCK_DIM: Rgb = [0x7f, 0x8c, 0x8d];
/// Chữ phụ.
pub const MUTED: Rgb = [0xa0, 0xaa, 0xab];
/// Chữ chính.
pub const FG: Rgb = [0xed, 0xf0, 0xf5];
/// Màu nhấn mặc định (xanh lá của distro). Người dùng đổi được (trung tâm điều khiển → Accent color,
/// hay `accent = …` trong `~/.config/tre/config`): mọi chỗ vẽ màu nhấn gọi [`accent`].
pub const ACCENT_DEFAULT: Rgb = [0x41, 0xc7, 0x7c];

/// Bảng màu nhấn chọn sẵn (tên hiện trong trang chọn màu).
pub const ACCENT_PRESETS: [(&str, Rgb); 10] = [
    ("Green", ACCENT_DEFAULT),
    ("Teal", [0x1a, 0xbc, 0x9c]),
    ("Blue", [0x3d, 0xae, 0xe9]),
    ("Indigo", [0x6c, 0x7b, 0xf5]),
    ("Purple", [0xa2, 0x6b, 0xe8]),
    ("Pink", [0xe8, 0x5c, 0xa8]),
    ("Red", [0xe8, 0x5a, 0x4f]),
    ("Orange", [0xf6, 0x8a, 0x3a]),
    ("Yellow", [0xf2, 0xc0, 0x3e]),
    ("Gray", [0x9a, 0xa5, 0xb1]),
];

/// Màu nhấn đang dùng, RGB gói trong một số (đổi được lúc đang chạy, từ mọi luồng).
static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(pack(ACCENT_DEFAULT));

const fn pack(c: Rgb) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// Màu nhấn: desktop đang xem, công tắc đang bật, cửa sổ đang chọn.
pub fn accent() -> Rgb {
    let v = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Chữ trên nền màu nhấn là chữ sáng (`FG`) thay vì chữ tối (`PAGE`): tính một lần lúc đổi màu, vì
/// `on_accent` được gọi nhiều lần mỗi lần vẽ.
static ON_ACCENT_LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Đổi màu nhấn của chương trình này (vẽ lại thì thấy).
pub fn set_accent(c: Rgb) {
    ON_ACCENT_LIGHT.store(on_color(c) == FG, std::sync::atomic::Ordering::Relaxed);
    ACCENT.store(pack(c), std::sync::atomic::Ordering::Relaxed);
}

/// Chữ, biểu tượng trên nền màu nhấn: tối trên màu sáng (như xanh lá mặc định), sáng trên màu tối.
pub fn on_accent() -> Rgb {
    if ON_ACCENT_LIGHT.load(std::sync::atomic::Ordering::Relaxed) { FG } else { PAGE }
}

/// Chữ tối hay sáng đọc rõ hơn trên nền `c` (theo độ sáng cảm nhận, WCAG).
pub fn on_color(c: Rgb) -> Rgb {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let l = 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);
    // Độ tương phản với chữ tối (PAGE) và chữ sáng (FG): chọn bên cao hơn.
    let (dark, light) = (0.0123_f32, 0.87_f32);
    if (l + 0.05) / (dark + 0.05) >= (light + 0.05) / (l + 0.05) { PAGE } else { FG }
}

/// Đọc mã màu: `41c77c`, `#41c77c`, `#4c7` (viết tắt), hoa thường đều được.
pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.trim().trim_start_matches('#');
    let digit = |c: char| c.to_digit(16);
    match h.len() {
        6 if h.chars().all(|c| c.is_ascii_hexdigit()) => {
            let v = u32::from_str_radix(h, 16).ok()?;
            Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
        }
        3 => {
            let d: Vec<u32> = h.chars().map(digit).collect::<Option<_>>()?;
            Some([(d[0] * 17) as u8, (d[1] * 17) as u8, (d[2] * 17) as u8])
        }
        _ => None,
    }
}

/// Mã màu dạng `#41c77c`.
pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Tên màu trong bảng chọn sẵn, không có thì mã hex.
pub fn accent_name(c: Rgb) -> String {
    ACCENT_PRESETS.iter().find(|(_, p)| *p == c).map_or_else(|| hex(c), |(n, _)| n.to_string())
}

/// Màu nhấn ghi trong cấu hình TRE (`accent = 41c77c`; dấu `#` mở đầu ghi chú nên không viết `#`).
/// Có nhiều dòng `accent` thì dòng hợp lệ cuối cùng thắng, như compositor đọc cấu hình.
pub fn accent_from_config(text: &str) -> Option<Rgb> {
    text.lines()
        .filter_map(|l| l.split('#').next())
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "accent").then(|| parse_hex(v)).flatten()
        })
        .last()
}

/// Đặt màu nhấn theo `~/.config/tre/config` (lúc chương trình mở). Không có thì giữ mặc định.
pub fn load_accent() {
    let text = platform::xdg::app_config_dir().and_then(|d| std::fs::read_to_string(d.join("config")).ok());
    if let Some(c) = text.as_deref().and_then(accent_from_config) {
        set_accent(c);
    }
}
/// Cảnh báo nhẹ (Caps Lock, âm lượng quá 100%).
pub const YELLOW: Rgb = [0xf9, 0xa5, 0x5b];
/// Lỗi, pin yếu, nút đóng cửa sổ đang rê chuột.
pub const RED: Rgb = [0xe6, 0x4e, 0x42];
/// Nút đóng cửa sổ đang bấm.
pub const RED_PRESSED: Rgb = [0xc4, 0x3f, 0x35];

/// Màu cho bộ vẽ GPU: RGBA 0…1, đã nhân sẵn với độ trong suốt `a`.
pub const fn rgba(c: Rgb, a: f32) -> [f32; 4] {
    [c[0] as f32 / 255.0 * a, c[1] as f32 / 255.0 * a, c[2] as f32 / 255.0 * a, a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_premultiplies() {
        assert_eq!(rgba(ACCENT_DEFAULT, 1.0), [0x41 as f32 / 255.0, 0xc7 as f32 / 255.0, 0x7c as f32 / 255.0, 1.0]);
        assert_eq!(rgba([255, 0, 0], 0.5), [0.5, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn hex_codes() {
        assert_eq!(parse_hex("#41c77c"), Some(ACCENT_DEFAULT));
        assert_eq!(parse_hex(" 41C77C "), Some(ACCENT_DEFAULT));
        assert_eq!(parse_hex("#fa0"), Some([0xff, 0xaa, 0x00]));
        assert_eq!(parse_hex("#41c77"), None);
        assert_eq!(parse_hex("zzzzzz"), None);
        assert_eq!(parse_hex(""), None);
        assert_eq!(hex([0x3d, 0xae, 0xe9]), "#3daee9");
        assert_eq!(accent_name(ACCENT_DEFAULT), "Green");
        assert_eq!(accent_name([1, 2, 3]), "#010203");
    }

    #[test]
    fn text_on_accent_stays_readable() {
        // Xanh lá mặc định: chữ tối như trước.
        assert_eq!(on_color(ACCENT_DEFAULT), PAGE);
        assert_eq!(on_color([0xf2, 0xc0, 0x3e]), PAGE, "vàng: chữ tối");
        // Mọi màu chọn sẵn đủ sáng để chữ tối đọc rõ hơn (tương phản WCAG ≥ 4,6 so với ≤ 3,2).
        assert!(ACCENT_PRESETS.iter().all(|(_, c)| on_color(*c) == PAGE));
        assert_eq!(on_color([0x20, 0x20, 0x80]), FG, "xanh navy tự nhập: chữ sáng");
    }

    #[test]
    fn accent_from_tre_config() {
        let text = "scale = 1.5\n# accent = ff0000 (ghi chú)\naccent = 3daee9   # xanh dương\n";
        assert_eq!(accent_from_config(text), Some([0x3d, 0xae, 0xe9]));
        assert_eq!(accent_from_config("accent = xyz\n"), None);
        assert_eq!(accent_from_config("terminal = konsole\n"), None);
        assert_eq!(accent_from_config("accent = 111111\naccent = 222222\naccent = sai\n"), Some([0x22; 3]), "dòng hợp lệ cuối thắng");
    }

    #[test]
    fn accent_can_change_at_runtime() {
        let before = accent();
        assert_eq!(on_accent(), on_color(before));
        set_accent([1, 2, 3]);
        assert_eq!((accent(), on_accent()), ([1, 2, 3], FG));
        set_accent(ACCENT_DEFAULT);
        assert_eq!(on_accent(), PAGE);
        set_accent(before);
    }
}
