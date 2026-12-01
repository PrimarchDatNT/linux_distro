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
/// Màu nhấn: desktop đang xem, công tắc đang bật, cửa sổ đang chọn.
pub const ACCENT: Rgb = [0x41, 0xc7, 0x7c];
/// Chữ trên nền màu nhấn.
pub const ON_ACCENT: Rgb = PAGE;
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
        assert_eq!(rgba(ACCENT, 1.0), [0x41 as f32 / 255.0, 0xc7 as f32 / 255.0, 0x7c as f32 / 255.0, 1.0]);
        assert_eq!(rgba([255, 0, 0], 0.5), [0.5, 0.0, 0.0, 0.5]);
    }
}
