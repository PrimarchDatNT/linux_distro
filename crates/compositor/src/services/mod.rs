//! Việc với bên ngoài compositor: chương trình con, IPC cho thanh bar, D-Bus chụp màn hình, dịch vụ
//! khay ứng dụng chạy nền, socket X11 cho app X11.

pub mod process;
#[cfg(target_os = "linux")]
pub mod ipc_server;
#[cfg(target_os = "linux")]
pub mod screenshot;
#[cfg(target_os = "linux")]
pub mod tray_watcher;
#[cfg(target_os = "linux")]
pub mod xwayland;
