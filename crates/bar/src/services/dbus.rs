#![cfg(target_os = "linux")]
//! Phần D-Bus (phiên người dùng) dùng chung cho các dịch vụ của thanh bar: khay ứng dụng, trình phát
//! nhạc, báo thiết bị cắm vào.

use std::sync::mpsc;
use std::time::Duration;

use zbus::blocking::{Connection, MessageIterator};

/// Kết nối D-Bus phiên người dùng, mỗi lời gọi chờ tối đa 3 giây (app treo không làm treo luồng).
pub fn session_bus() -> zbus::Result<Connection> {
    zbus::blocking::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build()
}

/// Nghe các tin khớp `rule` ở một luồng riêng, chuyển thành tin `M` gửi qua `tx` (bỏ tin `f` trả về
/// `None`). Luồng dừng khi bên nhận đóng.
pub fn listen<M: Send + 'static>(
    conn: &Connection,
    rule: &str,
    tx: mpsc::Sender<M>,
    f: impl Fn(&zbus::Message) -> Option<M> + Send + 'static,
) -> zbus::Result<()> {
    let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
    std::thread::spawn(move || {
        for msg in iter.flatten() {
            if let Some(m) = f(&msg) {
                if tx.send(m).is_err() {
                    break;
                }
            }
        }
    });
    Ok(())
}
