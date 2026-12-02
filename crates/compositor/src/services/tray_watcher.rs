#![cfg(target_os = "linux")]
//! Dịch vụ khay ứng dụng chạy nền `org.kde.StatusNotifierWatcher` trên D-Bus phiên người dùng: app
//! (Slack, Discord, Telegram, fcitx5…) ghi danh biểu tượng ở đây, thanh bar (host) đọc danh sách và
//! vẽ biểu tượng.
//!
//! Đặt ở compositor chứ không ở thanh bar, như KDE đặt trong kded chứ không trong plasmashell: thanh
//! bar mở lại (sập, hay vừa cài bản mới) thì danh sách vẫn còn. App Electron (Slack…) thấy watcher
//! biến mất thì tự gỡ biểu tượng và không ghi danh lại, nên watcher phải sống suốt phiên. Máy đã có
//! watcher khác (chạy lồng trong KDE) thì thôi.

use std::sync::{Arc, Mutex};

use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const PATH: &str = "/StatusNotifierWatcher";

/// Khoá của một app trong danh sách: tên trên bus (kèm đường dẫn đối tượng nếu app chỉ gửi đường
/// dẫn, kiểu libappindicator), đúng như watcher của KDE.
fn item_key(service: &str, sender: &str) -> String {
    if service.starts_with('/') { format!("{sender}{service}") } else { service.to_string() }
}

/// Tên trên bus của một khoá.
fn bus_name(key: &str) -> &str {
    key.find('/').map_or(key, |i| &key[..i])
}

struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let key = item_key(service, &sender);
        // Như KDE: tên không có ai trên bus thì bỏ (không bao giờ có tín hiệu rời bus để gỡ).
        let alive = match (zbus::fdo::DBusProxy::new(conn).await, zbus::names::BusName::try_from(bus_name(&key))) {
            (Ok(proxy), Ok(name)) => proxy.name_has_owner(name).await.unwrap_or(false),
            _ => false,
        };
        if !alive {
            return;
        }
        let added = {
            let mut items = self.items.lock().expect("khoá danh sách khay");
            if items.contains(&key) {
                false
            } else {
                items.push(key.clone());
                true
            }
        };
        if added {
            let _ = Self::status_notifier_item_registered(&emitter, &key).await;
        }
    }

    async fn register_status_notifier_host(&self, _service: &str, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().expect("khoá danh sách khay").clone()
    }

    /// Luôn có host: thanh bar mở lại sau vài giây cũng vẫn là có (app không gỡ biểu tượng).
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Giữ tên watcher (ngay, trước khi mở thanh bar, để bar không giữ mất) và phục vụ suốt phiên. Gọi
/// sau mọi lần đặt biến môi trường: zbus chạy thêm luồng.
pub fn start() {
    if let Err(e) = serve() {
        eprintln!("Không mở được dịch vụ khay ứng dụng (StatusNotifierWatcher): {e}");
    }
}

fn serve() -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::session()?.build()?;
    // Dựng đối tượng trước rồi mới giữ tên, để lời gọi tới ngay sau đó không bị mất.
    let items = Arc::new(Mutex::new(Vec::<String>::new()));
    conn.object_server().at(PATH, Watcher { items: items.clone() })?;
    match conn.request_name_with_flags(WATCHER, RequestNameFlags::DoNotQueue.into()) {
        Ok(RequestNameReply::PrimaryOwner) => {}
        _ => {
            eprintln!("Đã có dịch vụ khay ứng dụng khác (StatusNotifierWatcher): dùng dịch vụ đó.");
            return Ok(());
        }
    }
    // App thoát (tên của nó rời bus): bỏ khỏi danh sách, báo host.
    let rule = "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'";
    let iter = MessageIterator::for_match_rule(rule, &conn, Some(256))?;
    std::thread::Builder::new().name("tray-watcher".into()).spawn(move || watch_names(conn, iter, items))?;
    Ok(())
}

fn watch_names(conn: Connection, iter: MessageIterator, items: Arc<Mutex<Vec<String>>>) {
    for msg in iter.flatten() {
        let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else { continue };
        if !new.is_empty() {
            continue;
        }
        let gone: Vec<String> = {
            let mut list = items.lock().expect("khoá danh sách khay");
            let gone = list.iter().filter(|k| bus_name(k) == name).cloned().collect();
            list.retain(|k| bus_name(k) != name);
            gone
        };
        for key in gone {
            let _ = conn.emit_signal(None::<&str>, PATH, WATCHER, "StatusNotifierItemUnregistered", &(key.as_str(),));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_like_kde() {
        assert_eq!(item_key("org.kde.StatusNotifierItem-2740-1", ":1.5"), "org.kde.StatusNotifierItem-2740-1");
        assert_eq!(item_key("/org/ayatana/NotificationItem/slack", ":1.66"), ":1.66/org/ayatana/NotificationItem/slack");
        assert_eq!(bus_name(":1.66/org/ayatana/NotificationItem/slack"), ":1.66");
        assert_eq!(bus_name("org.kde.StatusNotifierItem-2740-1"), "org.kde.StatusNotifierItem-2740-1");
    }
}
