//! Việc chạy nền và đọc từ máy: trạng thái hệ thống (nmcli, wpctl…), khay ứng dụng và trình phát
//! nhạc (D-Bus), thiết bị cắm vào (udev), biểu tượng, ảnh bìa. Mỗi dịch vụ chạy ở luồng riêng và gửi
//! kết quả về vòng lặp sự kiện của thanh bar qua kênh.

pub mod apps;
pub mod art;
pub mod clipboard;
#[cfg(target_os = "linux")]
pub mod dbus;
#[cfg(target_os = "linux")]
pub mod devices;
pub mod icons;
pub mod mpris;
pub mod system;
pub mod tray;
pub mod zv;
