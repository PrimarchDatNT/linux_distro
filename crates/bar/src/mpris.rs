#![cfg(target_os = "linux")]
//! Trình phát nhạc qua MPRIS trên D-Bus (phiên người dùng), ở một luồng riêng như khay (tray.rs).
//!
//! - Tìm các trình phát (tên `org.mpris.MediaPlayer2.*`), đọc thuộc tính, theo dõi trình mở/tắt
//!   (NameOwnerChanged) và đổi bài, phát/dừng (PropertiesChanged).
//! - Chọn trình phát để điều khiển như KDE (xem mprismodel.rs), gửi trình đang chọn về thanh bar
//!   mỗi khi nó đổi; nhận việc từ phím trên bàn phím và gọi trình đang chọn.
//! - Ảnh bìa (art.rs) đọc ở luồng phụ (tải mạng có thể mất vài giây), nhớ lại theo địa chỉ.
//! - Mỗi lệnh gọi D-Bus có giới hạn 3 giây: một trình phát treo không làm treo cả phần này.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use zbus::blocking::{Connection, MessageIterator};
use zvariant::OwnedValue;

use crate::mprismodel::{Command, Multiplexer, PREFIX, Player, method_for};
use crate::traymodel::{Icon, as_string};

/// Cỡ ảnh bìa đọc về (pixel; đủ nét cho ô 44 pixel logic ở tỉ lệ 2).
const ART_SIZE: u32 = 96;
/// Nhớ tối đa chừng này ảnh bìa.
const ART_CACHE: usize = 32;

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
    /// Đọc xong ảnh bìa ở địa chỉ `url` (`None`: không đọc được).
    Art { url: String, icon: Option<Icon> },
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
        tx.clone(),
        |msg| {
            let sender = msg.header().sender()?.to_string();
            let (_iface, changed, invalidated): (String, HashMap<String, OwnedValue>, Vec<String>) =
                msg.body().deserialize().ok()?;
            Some(Msg::Props { sender, changed, invalidated: !invalidated.is_empty() })
        },
    )?;

    let mut state = State {
        conn,
        mux: Multiplexer::default(),
        owners: HashMap::new(),
        tx,
        art: HashMap::new(),
        loading: HashSet::new(),
    };
    let names: Vec<String> = state
        .conn
        .call_method(Some(DBUS), "/org/freedesktop/DBus", Some(DBUS), "ListNames", &())
        .ok()
        .and_then(|r| r.body().deserialize().ok())
        .unwrap_or_default();
    for name in names.iter().filter(|n| n.starts_with(PREFIX)) {
        state.add(name, None);
    }
    state.fill_art();
    let mut sent = state.mux.active().cloned();
    let _ = out.send(sent.clone());
    for msg in rx {
        state.handle(msg);
        state.fill_art();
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
    /// Để luồng đọc ảnh bìa báo về.
    tx: mpsc::Sender<Msg>,
    /// Ảnh bìa đã đọc theo địa chỉ (`None`: không đọc được, khỏi thử lại).
    art: HashMap<String, Option<Arc<Icon>>>,
    /// Địa chỉ đang đọc.
    loading: HashSet<String>,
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
            Msg::Art { url, icon } => {
                self.loading.remove(&url);
                if self.art.len() >= ART_CACHE {
                    self.art.clear();
                }
                self.art.insert(url, icon.map(Arc::new));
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

    /// Gắn ảnh bìa đã đọc cho các trình phát; địa chỉ chưa đọc thì đọc ở luồng phụ.
    fn fill_art(&mut self) {
        for p in &mut self.mux.players {
            if p.art_url.is_empty() || p.art.is_some() {
                continue;
            }
            match self.art.get(&p.art_url) {
                Some(icon) => p.art = icon.clone(),
                None if self.loading.insert(p.art_url.clone()) => {
                    let (url, tx) = (p.art_url.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let icon = crate::art::load(&url, ART_SIZE);
                        let _ = tx.send(Msg::Art { url, icon });
                    });
                }
                None => {}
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
