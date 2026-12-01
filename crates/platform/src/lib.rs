//! Phần dùng chung của compositor, thanh bar và màn khoá mà không dính tới giao diện hay Wayland:
//!
//! - [`xdg`]: thư mục theo chuẩn XDG (cấu hình, dữ liệu, trạng thái);
//! - [`keyfile`]: đọc file kiểu INI của freedesktop (`.desktop`, `kdeglobals`);
//! - [`qt_font`]: font ghi theo kiểu Qt, font chung đã chọn trong KDE;
//! - [`desktop_entry`]: luật chung của file `.desktop` (hiện trong desktop nào, mã `%u` trong `Exec`);
//! - [`path`]: tìm chương trình trong `PATH`;
//! - [`time`]: giờ, tên ngày và tháng (giao diện dùng tiếng Anh);
//! - [`secret`]: giữ mật khẩu và xoá trắng khi bỏ đi;
//! - [`input`]: mã nút chuột của Linux.
//!
//! Mọi hàm đọc biến môi trường đều có bản `*_from` nhận hàm đọc biến, để test không phải đổi biến
//! môi trường của cả chương trình.

pub mod desktop_entry;
pub mod input;
pub mod keyfile;
pub mod path;
pub mod qt_font;
pub mod secret;
pub mod time;
pub mod xdg;
