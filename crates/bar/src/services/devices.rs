//! Báo thiết bị vừa cắm, như Device Notifier của KDE (applet của Plasma, ngoài Plasma không có):
//!
//! - điện thoại, máy ảnh (MTP / PTP): thông báo "Pixel 6a connected", bấm thì mở tệp trong máy
//!   bằng Dolphin (`mtp:/`, cần kio-extras);
//! - USB, thẻ nhớ có hệ thống tệp: thông báo tên ổ và dung lượng, bấm thì gắn ổ (udisksctl) rồi mở
//!   bằng trình quản lý tệp mặc định (`xdg-open`; trong TRE theo `~/.config/tre-mimeapps.list`).
//!
//! Chuột, bàn phím, bộ phát Bluetooth, điện thoại chỉ bật gỡ lỗi (ADB) không báo. Rút thiết bị thì
//! thông báo của nó tự đóng. Thiết bị đã cắm sẵn lúc vào phiên không báo.
//!
//! Một luồng nghe udev (thiết bị cắm / rút), một luồng gửi thông báo qua D-Bus
//! (org.freedesktop.Notifications, phiên này là mako), một luồng nghe người dùng bấm thông báo; bấm
//! thì gửi lệnh mở về vòng sự kiện của thanh bar (compositor chạy, kèm mã kích hoạt).

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, Mode, PostAction};

use crate::model::devices::{Found, Launch, Opener, classify, dolphin_ids, folder_app_ids};
use crate::services::dbus;

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

enum Msg {
    Added { key: String, found: Found },
    Removed { key: String },
}

/// Bắt đầu theo dõi thiết bị. Kênh trả về nhận lệnh mở khi người dùng bấm thông báo.
pub fn spawn() -> Channel<Launch> {
    let (out, ch) = channel::channel();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(e) = watch_udev(tx) {
            eprintln!("Không theo dõi được thiết bị cắm vào (udev): {e}");
        }
    });
    std::thread::spawn(move || {
        if let Err(e) = notify_loop(rx, out) {
            eprintln!("Không gửi được thông báo thiết bị (D-Bus): {e}");
        }
    });
    ch
}

/// Nghe udev: thiết bị USB và ổ đĩa cắm / rút.
fn watch_udev(tx: mpsc::Sender<Msg>) -> Result<(), Box<dyn std::error::Error>> {
    let socket = udev::MonitorBuilder::new()?.match_subsystem_devtype("usb", "usb_device")?.match_subsystem("block")?.listen()?;
    let mut lp: EventLoop<()> = EventLoop::try_new()?;
    lp.handle()
        .insert_source(Generic::new(socket, Interest::READ, Mode::Level), move |_, socket, _| {
            for event in socket.iter() {
                let dev = event.device();
                let key = dev.syspath().to_string_lossy().to_string();
                let msg = match event.event_type() {
                    udev::EventType::Add => {
                        let s = |o: Option<&std::ffi::OsStr>| o.map(|v| v.to_string_lossy().to_string()).unwrap_or_default();
                        let prop = |k: &str| dev.property_value(k).map(|v| v.to_string_lossy().to_string());
                        let size = dev.attribute_value("size").and_then(|v| v.to_str()?.trim().parse::<u64>().ok()).map(|n| n * 512);
                        let node = dev.devnode().map(|p| p.to_string_lossy().to_string());
                        classify(&s(dev.subsystem()), &s(dev.devtype()), &prop, size, node.as_deref())
                            .map(|found| Msg::Added { key, found })
                    }
                    udev::EventType::Remove => Some(Msg::Removed { key }),
                    _ => None,
                };
                if let Some(m) = msg {
                    let _ = tx.send(m);
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.error)?;
    loop {
        lp.dispatch(None, &mut ())?;
    }
}

/// Gửi / đóng thông báo; một luồng khác nghe người dùng bấm thông báo.
fn notify_loop(rx: mpsc::Receiver<Msg>, out: channel::Sender<Launch>) -> zbus::Result<()> {
    // Không chờ quá 3 giây: máy chưa có trình hiện thông báo thì D-Bus có thể chờ 25 giây.
    let conn = dbus::session_bus()?;
    let commands: Commands = Arc::default();
    listen_clicks(&conn, commands.clone(), out)?;
    let mut finder = crate::services::icons::IconFinder::for_apps();
    let mut shown: HashMap<String, u32> = HashMap::new();
    for msg in rx {
        match msg {
            Msg::Added { key, found } => {
                let icon = found
                    .icons
                    .iter()
                    .find_map(|n| finder.find(n, None, 48))
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                let mut hints: HashMap<&str, zvariant::Value> = HashMap::new();
                hints.insert("category", zvariant::Value::from("device.added"));
                hints.insert("urgency", zvariant::Value::U8(1));
                let replaces = shown.get(&key).copied().unwrap_or(0);
                let actions = vec!["default", "Open"];
                let reply = conn.call_method(
                    Some(DEST),
                    PATH,
                    Some(DEST),
                    "Notify",
                    &("Devices", replaces, icon.as_str(), found.summary.as_str(), found.body.as_str(), actions, hints, 10_000i32),
                );
                match reply.and_then(|r| r.body().deserialize::<u32>()) {
                    Ok(id) => {
                        shown.insert(key, id);
                        if let Ok(mut c) = commands.lock() {
                            c.insert(id, (found.command, found.opener));
                        }
                    }
                    Err(e) => eprintln!("Không hiện được thông báo thiết bị: {e}"),
                }
            }
            Msg::Removed { key } => {
                if let Some(id) = shown.remove(&key) {
                    let _ = conn.call_method(Some(DEST), PATH, Some(DEST), "CloseNotification", &(id,));
                    if let Ok(mut c) = commands.lock() {
                        c.remove(&id);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Lệnh mở của từng thông báo đang hiện, theo mã thông báo.
type Commands = Arc<Mutex<HashMap<u32, (String, Opener)>>>;

/// Tên file .desktop của trình quản lý tệp mặc định (`xdg-mime` đọc mimeapps.list của desktop
/// đang chạy, theo `XDG_CURRENT_DESKTOP`).
fn default_folder_app() -> Option<String> {
    let out = std::process::Command::new("xdg-mime").args(["query", "default", "inode/directory"]).output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !id.is_empty()).then_some(id)
}

/// Người dùng bấm thông báo (ActionInvoked): gửi lệnh mở về thanh bar.
fn listen_clicks(conn: &zbus::blocking::Connection, commands: Commands, out: channel::Sender<Launch>) -> zbus::Result<()> {
    let rule = format!("type='signal',interface='{DEST}',member='ActionInvoked'");
    let iter = zbus::blocking::MessageIterator::for_match_rule(rule.as_str(), conn, Some(64))?;
    std::thread::spawn(move || {
        for msg in iter.flatten() {
            let Ok((id, _action)) = msg.body().deserialize::<(u32, String)>() else { continue };
            let command = commands.lock().ok().and_then(|c| c.get(&id).cloned());
            if let Some((command, opener)) = command {
                let app_ids = match opener {
                    Opener::Dolphin => dolphin_ids(),
                    Opener::Folders => folder_app_ids(default_folder_app().as_deref()),
                };
                if out.send(Launch { command, app_ids }).is_err() {
                    break;
                }
            }
        }
    });
    Ok(())
}
