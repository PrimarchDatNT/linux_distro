//! Khay ứng dụng chạy nền (StatusNotifierItem + com.canonical.dbusmenu trên D-Bus): `props` đọc
//! giá trị D-Bus thành mô hình (mọi hệ điều hành, có test), `worker` nói chuyện với app ở một luồng
//! riêng (chỉ Linux).

pub mod props;
#[cfg(target_os = "linux")]
mod worker;

#[cfg(target_os = "linux")]
pub use worker::{Tray, spawn};
