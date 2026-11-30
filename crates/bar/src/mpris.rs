#![cfg(target_os = "linux")]
//! Trình phát nhạc qua MPRIS trên D-Bus (phiên người dùng), ở một luồng riêng như khay (tray.rs).
//!
//! - Tìm các trình phát (tên `org.mpris.MediaPlayer2.*`), đọc thuộc tính, theo dõi trình mở/tắt
//!   (NameOwnerChanged) và đổi bài, phát/dừng (PropertiesChanged).
//! - Chọn trình phát để điều khiển như KDE (xem mprismodel.rs), gửi trình đang chọn về thanh bar
//!   mỗi khi nó đổi; nhận việc từ phím trên bàn phím và gọi trình đang chọn.
//! - Mỗi lệnh gọi D-Bus có giới hạn 3 giây: một trình phát treo không làm treo cả phần này.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use zbus::blocking::{Connection, MessageIterator};
use zvariant::OwnedValue;

use crate::mprismodel::{Command, Multiplexer, PREFIX, Player, method_for};
use crate::traymodel::as_string;

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";

/// Đầu gửi việc cho luồng MPRIS.
pub struct Mpris {
    tx: mpsc::Sender<Msg>,
}

impl Mpris {
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(Msg::Command(cmd));
    }
}

enum Msg {
    /// Một tên trên bus đổi chủ (rời bus khi `new` rỗng).
    NameOwner { name: String, new: String },
    /// Thuộc tính của trình phát (theo tên duy nhất `sender`) đổi.
    Props { sender: String, changed: HashMap<String, OwnedValue>, invalidated: bool },
    Command(Command),
}

/// Bật luồng MPRIS. Trình phát đang chọn (hoặc không có) gửi về vòng lặp chính mỗi khi đổi.
pub fn spawn() -> (Mpris, Channel<Option<Player>>) {
    let (tx, rx) = mpsc::channel();
    let (out, ch) = channel::channel();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        if let Err(e) = run(tx2, rx, out) {
            eprintln!("Không theo dõi được trình phát nhạc (D-Bus): {e}");
        }
    });
    (Mpris { tx }, ch)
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

fn run(tx: mpsc::Sender<Msg>, rx: mpsc::Receiver<Msg>, out: channel::Sender<Option<Player>>) -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
    listen(
        &conn,
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
        tx.clone(),
        |msg| {
            let (name, _old, new): (String, String, String) = msg.body().deserialize().ok()?;
            Some(Msg::NameOwner { name, new })
        },
    )?;
    listen(
        &conn,
        "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2',arg0='org.mpris.MediaPlayer2.Player'",
        tx,
        |msg| {
            let sender = msg.header().sender()?.to_string();
            let (_iface, changed, invalidated): (String, HashMap<String, OwnedValue>, Vec<String>) =
                msg.body().deserialize().ok()?;
            Some(Msg::Props { sender, changed, invalidated: !invalidated.is_empty() })
        },
    )?;

    let mut state = State { conn, mux: Multiplexer::default(), owners: HashMap::new() };
    let names: Vec<String> = state
        .conn
        .call_method(Some(DBUS), "/org/freedesktop/DBus", Some(DBUS), "ListNames", &())
        .ok()
        .and_then(|r| r.body().deserialize().ok())
        .unwrap_or_default();
    for name in names.iter().filter(|n| n.starts_with(PREFIX)) {
        state.add(name, None);
    }
    let mut sent = state.mux.active().cloned();
    let _ = out.send(sent.clone());
    for msg in rx {
        state.handle(msg);
        let now = state.mux.active().cloned();
        if now != sent {
            sent = now;
            if out.send(sent.clone()).is_err() {
                break;
            }
        }
    }
    Ok(())
}

struct State {
    conn: Connection,
    mux: Multiplexer,
    /// Tên duy nhất (`:1.42`) → tên trình phát, để nhận ra tín hiệu của trình nào.
    owners: HashMap<String, String>,
}

impl State {
    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::NameOwner { name, new } => {
                if !name.starts_with(PREFIX) {
                    return;
                }
                self.owners.retain(|_, n| *n != name);
                self.mux.remove(&name);
                if !new.is_empty() {
                    self.add(&name, Some(new));
                }
            }
            Msg::Props { sender, changed, invalidated } => {
                let Some(name) = self.owners.get(&sender).cloned() else { return };
                if invalidated {
                    // Trình phát chỉ báo "đã đổi" mà không gửi giá trị: đọc lại cả.
                    if let Some(props) = self.get_all(&name) {
                        self.mux.update(&name, &props);
                    }
                } else {
                    self.mux.update(&name, &changed);
                }
            }
            Msg::Command(cmd) => {
                let Some(p) = self.mux.active() else { return };
                let Some((method, seek)) = method_for(cmd, p) else { return };
                let name = p.name.clone();
                let result = match seek {
                    Some(us) => self.conn.call_method(Some(name.as_str()), PATH, Some(PLAYER_IFACE), method, &(us,)),
                    None => self.conn.call_method(Some(name.as_str()), PATH, Some(PLAYER_IFACE), method, &()),
                };
                if let Err(e) = result {
                    eprintln!("Trình phát {name} không làm được {method}: {e}");
                }
            }
        }
    }

    fn get_all(&self, name: &str) -> Option<HashMap<String, OwnedValue>> {
        let reply = self.conn.call_method(Some(name), PATH, Some(PROPS_IFACE), "GetAll", &(PLAYER_IFACE,)).ok()?;
        reply.body().deserialize().ok()
    }

    /// Đọc một trình phát mới và thêm vào danh sách. `owner`: tên duy nhất nếu đã biết.
    fn add(&mut self, name: &str, owner: Option<String>) {
        let Some(props) = self.get_all(name) else { return };
        let mut player = Player::new(name);
        player.apply(&props);
        player.identity = self
            .conn
            .call_method(Some(name), PATH, Some(PROPS_IFACE), "Get", &(ROOT_IFACE, "Identity"))
            .ok()
            .and_then(|r| r.body().deserialize::<OwnedValue>().ok())
            .and_then(|v| as_string(&v))
            .unwrap_or_default();
        let owner = owner.or_else(|| {
            self.conn
                .call_method(Some(DBUS), "/org/freedesktop/DBus", Some(DBUS), "GetNameOwner", &(name,))
                .ok()
                .and_then(|r| r.body().deserialize::<String>().ok())
        });
        if let Some(owner) = owner {
            self.owners.insert(owner, name.to_string());
        }
        self.mux.add(player);
    }
}
