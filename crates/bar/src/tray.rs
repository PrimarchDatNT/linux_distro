#![cfg(target_os = "linux")]
//! Khay ứng dụng chạy nền qua D-Bus (phiên người dùng), ở một luồng riêng.
//!
//! - App (Discord, Steam, Telegram, nm-applet, fcitx5…) đăng ký biểu tượng với
//!   `org.kde.StatusNotifierWatcher`. Chưa ai giữ tên đó (không chạy KDE hay waybar) thì bar tự làm
//!   watcher: ghi danh sách app, bỏ app khi tên của nó rời bus.
//! - Bar làm host: đọc thuộc tính từng app (StatusNotifierItem), nghe tín hiệu đổi biểu tượng/tên/
//!   trạng thái, gọi Activate khi bấm, lấy menu và bấm mục menu (com.canonical.dbusmenu).
//! - Mỗi lệnh gọi D-Bus có giới hạn 3 giây: một app treo không làm treo khay.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zvariant::{OwnedValue, Value};

use crate::icons::IconFinder;
use crate::traymodel::{self, MenuItem, TrayAction, TrayItem, TrayUpdate};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
/// Cỡ biểu tượng lấy về (pixel); bar thu nhỏ khi vẽ.
const ICON_SIZE: u32 = 48;

/// Đầu gửi việc cho luồng khay.
pub struct Tray {
    tx: mpsc::Sender<Msg>,
}

impl Tray {
    pub fn send(&self, action: TrayAction) {
        let _ = self.tx.send(Msg::Action(action));
    }
}

enum Msg {
    /// Danh sách app của watcher đổi.
    ItemsChanged,
    /// Một app báo đổi biểu tượng, tên, trạng thái…
    ItemSignal { sender: String, path: String },
    /// Một tên trên bus đổi chủ (rời bus khi `new` rỗng).
    NameOwner { name: String, new: String },
    Action(TrayAction),
}

/// Bật luồng khay. Danh sách app và menu gửi về vòng lặp chính qua kênh trả về.
pub fn spawn() -> (Tray, Channel<TrayUpdate>) {
    let (tx, rx) = mpsc::channel();
    let (out, ch) = channel::channel();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        if let Err(e) = run(tx2, rx, out) {
            eprintln!("Khay ứng dụng chạy nền không chạy được (D-Bus): {e}");
        }
    });
    (Tray { tx }, ch)
}

/// Watcher của bar (khi máy chưa có watcher nào khác).
struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
    tx: mpsc::Sender<Msg>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        // App kiểu libappindicator chỉ gửi đường dẫn đối tượng: ghép với tên của nó trên bus.
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let key = if service.starts_with('/') { format!("{sender}{service}") } else { service.to_string() };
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
            let _ = self.tx.send(Msg::ItemsChanged);
        }
    }

    async fn register_status_notifier_host(&self, _service: &str, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().expect("khoá danh sách khay").clone()
    }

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

/// Tách khoá của app thành (tên trên bus, đường dẫn đối tượng).
fn split_key(key: &str) -> (&str, &str) {
    match key.find('/') {
        Some(i) => (&key[..i], &key[i..]),
        None => (key, "/StatusNotifierItem"),
    }
}

/// Nghe các tin khớp `rule` ở một luồng riêng, chuyển thành `Msg`.
fn listen(
    conn: &Connection,
    rule: &str,
    tx: mpsc::Sender<Msg>,
    f: impl Fn(&zbus::Message) -> Option<Msg> + Send + 'static,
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

fn run(tx: mpsc::Sender<Msg>, rx: mpsc::Receiver<Msg>, out: channel::Sender<TrayUpdate>) -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
    let shared = Arc::new(Mutex::new(Vec::<String>::new()));
    let own = matches!(
        conn.request_name_with_flags(WATCHER, RequestNameFlags::DoNotQueue.into()),
        Ok(RequestNameReply::PrimaryOwner)
    );
    if own {
        conn.object_server().at(WATCHER_PATH, Watcher { items: shared.clone(), tx: tx.clone() })?;
    }
    let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
    let _ = conn.request_name(host.as_str());
    if !own {
        let _ = conn.call_method(Some(WATCHER), WATCHER_PATH, Some(WATCHER), "RegisterStatusNotifierHost", &(host.as_str(),));
    }

    listen(&conn, "type='signal',interface='org.kde.StatusNotifierItem'", tx.clone(), |msg| {
        let h = msg.header();
        Some(Msg::ItemSignal { sender: h.sender()?.to_string(), path: h.path()?.to_string() })
    })?;
    listen(
        &conn,
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'",
        tx.clone(),
        |msg| {
            let (name, _old, new): (String, String, String) = msg.body().deserialize().ok()?;
            Some(Msg::NameOwner { name, new })
        },
    )?;
    if !own {
        listen(&conn, "type='signal',interface='org.kde.StatusNotifierWatcher'", tx.clone(), |_| Some(Msg::ItemsChanged))?;
    }
    let _ = tx.send(Msg::ItemsChanged);

    let mut state = State { conn, own, shared, known: Vec::new(), finder: IconFinder::new() };
    for msg in rx {
        state.handle(msg, &out);
    }
    Ok(())
}

/// Một app đã biết.
struct Known {
    item: TrayItem,
    /// Tên trên bus để gọi, và tên duy nhất của nó (để nhận ra tín hiệu nó gửi).
    dest: String,
    owner: String,
    path: String,
    menu: Option<String>,
}

struct State {
    conn: Connection,
    own: bool,
    shared: Arc<Mutex<Vec<String>>>,
    known: Vec<Known>,
    finder: IconFinder,
}

impl State {
    fn handle(&mut self, msg: Msg, out: &channel::Sender<TrayUpdate>) {
        let changed = match msg {
            Msg::ItemsChanged => self.sync_items(),
            Msg::ItemSignal { sender, path } => {
                let Some(i) = self.known.iter().position(|k| k.owner == sender && k.path == path) else { return };
                let key = self.known[i].item.key.clone();
                match self.fetch(&key) {
                    Some(k) if k.item != self.known[i].item => {
                        self.known[i] = k;
                        true
                    }
                    _ => false,
                }
            }
            Msg::NameOwner { name, new } => {
                if !new.is_empty() {
                    return;
                }
                let gone: Vec<String> =
                    self.known.iter().filter(|k| k.dest == name || k.owner == name).map(|k| k.item.key.clone()).collect();
                if self.own {
                    let mut shared = self.shared.lock().expect("khoá danh sách khay");
                    shared.retain(|key| split_key(key).0 != name);
                }
                for key in &gone {
                    if self.own {
                        let _ = self.conn.emit_signal(None::<&str>, WATCHER_PATH, WATCHER, "StatusNotifierItemUnregistered", &(key.as_str(),));
                    }
                }
                self.known.retain(|k| !gone.contains(&k.item.key));
                !gone.is_empty()
            }
            Msg::Action(action) => {
                self.act(action, out);
                false
            }
        };
        if changed {
            let _ = out.send(TrayUpdate::Items(self.known.iter().map(|k| k.item.clone()).collect()));
        }
    }

    /// Đọc lại danh sách app của watcher: thêm app mới, bỏ app đã đi.
    fn sync_items(&mut self) -> bool {
        let keys: Vec<String> = if self.own {
            self.shared.lock().expect("khoá danh sách khay").clone()
        } else {
            self.get_prop(WATCHER, WATCHER_PATH, WATCHER, "RegisteredStatusNotifierItems")
                .and_then(|v| Vec::<String>::try_from(v).ok())
                .unwrap_or_default()
        };
        let before = self.known.len();
        self.known.retain(|k| keys.contains(&k.item.key));
        let mut changed = self.known.len() != before;
        for key in keys {
            if self.known.iter().any(|k| k.item.key == key) {
                continue;
            }
            if let Some(k) = self.fetch(&key) {
                self.known.push(k);
                changed = true;
            }
        }
        changed
    }

    fn get_prop(&self, dest: &str, path: &str, iface: &str, name: &str) -> Option<OwnedValue> {
        let reply = self.conn.call_method(Some(dest), path, Some(PROPS_IFACE), "Get", &(iface, name)).ok()?;
        reply.body().deserialize::<OwnedValue>().ok()
    }

    /// Đọc thuộc tính của một app; biểu tượng theo tên thì tìm trong theme biểu tượng.
    fn fetch(&mut self, key: &str) -> Option<Known> {
        let (dest, path) = split_key(key);
        let reply = self.conn.call_method(Some(dest), path, Some(PROPS_IFACE), "GetAll", &(ITEM_IFACE,)).ok()?;
        let props: HashMap<String, OwnedValue> = reply.body().deserialize().ok()?;
        let mut item = traymodel::item_from_props(key, &props);
        let text = |k: &str| props.get(k).and_then(|v| traymodel::as_string(v)).unwrap_or_default();
        if item.icon.is_none() {
            let attention = item.status == traymodel::Status::NeedsAttention;
            let name = if attention && !text("AttentionIconName").is_empty() { text("AttentionIconName") } else { text("IconName") };
            let theme_path = text("IconThemePath");
            if !name.is_empty() {
                let extra = (!theme_path.is_empty()).then(|| Path::new(&theme_path));
                item.icon = self.finder.load(&name, extra, ICON_SIZE);
            }
        }
        let owner = if dest.starts_with(':') {
            dest.to_string()
        } else {
            self.conn
                .call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetNameOwner", &(dest,))
                .ok()
                .and_then(|r| r.body().deserialize::<String>().ok())
                .unwrap_or_default()
        };
        let menu = Some(text("Menu")).filter(|m| !m.is_empty() && m != "/" && m != "/NO_DBUSMENU");
        Some(Known { item, dest: dest.to_string(), owner, path: path.to_string(), menu })
    }

    /// Gọi một hàm của biểu tượng mà không chờ trả lời (Activate, SecondaryActivate không trả về
    /// gì): app đang đứng hình (Slack chờ D-Bus 25 giây…) không làm kẹt cả khay.
    fn call_no_reply(&self, dest: &str, path: &str, method: &str, body: &(i32, i32)) {
        let msg = zbus::Message::method_call(path, method)
            .and_then(|b| b.destination(dest))
            .and_then(|b| b.interface(ITEM_IFACE))
            .and_then(|b| b.with_flags(zbus::message::Flags::NoReplyExpected))
            .and_then(|b| b.build(body));
        if let Ok(msg) = msg {
            let _ = self.conn.send(&msg);
        }
    }

    fn act(&mut self, action: TrayAction, out: &channel::Sender<TrayUpdate>) {
        let find = |key: &str| self.known.iter().find(|k| k.item.key == key);
        match action {
            TrayAction::Activate { key, x, y } => {
                if let Some(k) = find(&key) {
                    self.call_no_reply(&k.dest, &k.path, "Activate", &(x, y));
                    // Tiến trình sở hữu biểu tượng: compositor đưa cửa sổ của nó ra trước.
                    let owner = if k.owner.is_empty() { k.dest.as_str() } else { k.owner.as_str() };
                    let pid = self
                        .conn
                        .call_method(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            Some("org.freedesktop.DBus"),
                            "GetConnectionUnixProcessID",
                            &(owner,),
                        )
                        .ok()
                        .and_then(|r| r.body().deserialize::<u32>().ok());
                    if let Some(pid) = pid {
                        let _ = out.send(TrayUpdate::Activated { pid });
                    }
                }
            }
            TrayAction::Secondary { key, x, y } => {
                if let Some(k) = find(&key) {
                    self.call_no_reply(&k.dest, &k.path, "SecondaryActivate", &(x, y));
                }
            }
            TrayAction::Scroll { key, delta, horizontal } => {
                if let Some(k) = find(&key) {
                    let orientation = if horizontal { "horizontal" } else { "vertical" };
                    let _ = self.conn.call_method(Some(k.dest.as_str()), k.path.as_str(), Some(ITEM_IFACE), "Scroll", &(delta, orientation));
                }
            }
            TrayAction::OpenMenu { key } => {
                let items = find(&key).and_then(|k| Some((k.dest.clone(), k.menu.clone()?))).map(|(dest, menu)| self.menu(&dest, &menu));
                let _ = out.send(TrayUpdate::Menu { key, items: items.unwrap_or_default() });
            }
            TrayAction::MenuEvent { key, id } => {
                if let Some((dest, menu)) = find(&key).and_then(|k| Some((k.dest.clone(), k.menu.clone()?))) {
                    let data = Value::from(0i32);
                    let _ = self.conn.call_method(Some(dest.as_str()), menu.as_str(), Some(MENU_IFACE), "Event", &(id, "clicked", data, 0u32));
                }
            }
        }
    }

    /// Cây menu của app (các mục con của gốc).
    fn menu(&self, dest: &str, path: &str) -> Vec<MenuItem> {
        // Báo app sắp mở menu (một số app dựng menu lúc này); không trả lời cũng không sao.
        let _ = self.conn.call_method(Some(dest), path, Some(MENU_IFACE), "AboutToShow", &(0i32,));
        let Ok(reply) = self.conn.call_method(Some(dest), path, Some(MENU_IFACE), "GetLayout", &(0i32, -1i32, Vec::<&str>::new()))
        else {
            return Vec::new();
        };
        type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));
        let Ok((_, (_, _, children))) = reply.body().deserialize::<Layout>() else { return Vec::new() };
        children.iter().filter_map(|c| traymodel::menu_node(c)).collect()
    }
}
