//! Bộ phận giao diện dùng chung cho thanh bar, màn khoá và thanh tiêu đề của compositor. Mọi thứ vẽ
//! bằng CPU lên `textrender::Canvas`, không phụ thuộc Wayland, chạy và xem trước được trên mọi hệ
//! điều hành:
//!
//! - [`palette`]: bảng màu Materia Manjaro, mỗi màu một tên;
//! - [`Painter`]: vẽ chữ và hình theo pixel logic (tự nhân tỉ lệ màn hình);
//! - [`text`]: đo, cắt bớt chữ, đặt đường chân chữ;
//! - [`fonts`]: nạp font giao diện (font chung của KDE, Google Sans, RobotoMono Nerd Font, font dự phòng);
//! - [`lucide`]: biểu tượng giao diện (ký tự của font Lucide);
//! - [`fontconfig`]: tìm file font theo họ và độ đậm như app Qt, GTK;
//! - [`icon`]: ảnh biểu tượng RGBA và cách vẽ thu nhỏ;
//! - [`shape`]: bo góc cả ảnh, trộn ảnh trong suốt;
//! - [`region`]: vùng bấm và tìm vùng dưới con trỏ;
//! - [`pixels`], [`scale`]: đổi ảnh sang định dạng bộ đệm Wayland, tỉ lệ bộ đệm;
//! - [`png`]: ghi ảnh xem trước;
//! - `wl` (tính năng `wayland`, chỉ Linux): phần smithay-client-toolkit dùng chung cho các client.

pub mod fontconfig;
pub mod fonts;
pub mod icon;
pub mod lucide;
pub mod painter;
pub mod palette;
pub mod pixels;
pub mod png;
pub mod region;
pub mod scale;
pub mod shape;
pub mod text;
#[cfg(all(target_os = "linux", feature = "wayland"))]
pub mod wl;

pub use icon::Icon;
pub use painter::Painter;
pub use region::{Region, hit_test};
