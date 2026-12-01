//! Việc với bên ngoài compositor: chương trình con, IPC cho thanh bar, D-Bus chụp màn hình.

pub mod process;
#[cfg(target_os = "linux")]
pub mod ipc_server;
#[cfg(target_os = "linux")]
pub mod screenshot;
