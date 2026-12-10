//! Vẽ bằng CPU (textrender) và tìm chỗ bấm: thanh bar, trung tâm điều khiển, menu ứng dụng, bảng mức.
//! Không biết Wayland: nhận dữ liệu, trả về ảnh và vùng bấm; xem trước được trên mọi hệ điều hành.

pub mod bar;
pub mod glyphs;
pub mod launcher;
pub mod osd;
pub mod panel;

/// Ảnh của một bảng nổi (trung tâm điều khiển, menu ứng dụng, bảng mức) thành BGRA có bo góc
/// `radius` và viền 1 px, để đặt lên bề mặt Argb8888.
pub fn popup_argb(canvas: &textrender::Canvas, scale: f32, radius: f32) -> Vec<u8> {
    ui_kit::shape::rounded_argb(canvas, scale, radius, ui_kit::palette::LINE)
}

/// Như [`popup_argb`] nhưng chỉ tính lại các hàng `rows`, ghi vào ảnh BGRA `out` đã có của cả bảng.
pub fn popup_argb_rows(canvas: &textrender::Canvas, scale: f32, radius: f32, rows: std::ops::Range<u32>, out: &mut [u8]) {
    ui_kit::shape::rounded_argb_rows(canvas, scale, radius, ui_kit::palette::LINE, rows, out);
}
