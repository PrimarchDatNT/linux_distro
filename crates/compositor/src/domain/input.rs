//! Kiểu dữ liệu của bàn phím, chuột dùng chung giữa các tầng (không dính Smithay).

/// Phím chính cho phím tắt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mod {
    Alt,
    Super,
}

/// Hình con trỏ compositor muốn hiện (khi chuột không nằm trên app). Backend winit đổi con trỏ
/// của cửa sổ theo giá trị này; backend phần cứng vẽ hình tương ứng trong theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Default,
    /// Mũi tên co giãn trái/phải (khe giữa hai ô đặt cạnh nhau).
    ResizeH,
    /// Mũi tên co giãn trên/dưới (khe giữa hai ô xếp chồng).
    ResizeV,
    /// Đang kéo di chuyển cửa sổ tự do.
    Move,
    /// Đang kéo góc trên trái hoặc dưới phải.
    ResizeNwse,
    /// Đang kéo góc trên phải hoặc dưới trái.
    ResizeNesw,
}
