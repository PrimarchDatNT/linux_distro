//! Trình phát nhạc (MPRIS trên D-Bus): `props` đọc thuộc tính D-Bus vào mô hình (mọi hệ điều hành,
//! có test), `worker` nói chuyện với các trình phát ở một luồng riêng (chỉ Linux).

pub mod props;
#[cfg(target_os = "linux")]
mod worker;

#[cfg(target_os = "linux")]
pub use worker::{Mpris, spawn};
