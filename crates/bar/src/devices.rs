//! Báo thiết bị vừa cắm, như Device Notifier của KDE (applet của Plasma, ngoài Plasma không có):
//!
//! - điện thoại, máy ảnh (MTP / PTP): thông báo "Pixel 6a connected", bấm thì mở tệp trong máy
//!   bằng Dolphin (`mtp:/`, cần kio-extras);
//! - USB, thẻ nhớ có hệ thống tệp: thông báo tên ổ và dung lượng, bấm thì gắn ổ (udisksctl) rồi mở
//!   bằng Dolphin.
//!
//! Chuột, bàn phím, bộ phát Bluetooth, điện thoại chỉ bật gỡ lỗi (ADB) không báo. Rút thiết bị thì
//! thông báo của nó tự đóng. Thiết bị đã cắm sẵn lúc vào phiên không báo.
//!
//! Một luồng nghe udev (thiết bị cắm / rút), một luồng gửi thông báo qua D-Bus
//! (org.freedesktop.Notifications, phiên này là mako), một luồng nghe người dùng bấm thông báo; bấm
//! thì gửi lệnh mở về vòng sự kiện của thanh bar (compositor chạy, kèm mã kích hoạt).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(test)]
use std::collections::HashMap;

/// Thiết bị đáng báo, đọc từ thuộc tính udev.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub summary: String,
    pub body: String,
    /// Tên biểu tượng (tìm trong theme).
    pub icons: &'static [&'static str],
    /// Lệnh chạy qua `sh -c` khi bấm thông báo.
    pub command: String,
}

/// Lệnh mở app khi bấm thông báo: chuyển cho compositor chạy (`ipc::Command::Launch`).
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub command: String,
}

const DOLPHIN_IDS: [&str; 2] = ["org.kde.dolphin", "dolphin"];

/// Tên app Dolphin để compositor nhận ra cửa sổ của nó.
pub fn dolphin_ids() -> Vec<String> {
    DOLPHIN_IDS.iter().map(|s| s.to_string()).collect()
}

/// Tên thiết bị trong udev (`Pixel_6a`) thành chữ đọc được (`Pixel 6a`).
fn pretty(name: &str) -> String {
    name.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Dung lượng kiểu "29.1 GB" (đơn vị 1000, như trình quản lý tệp).
pub fn human_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < units.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 { format!("{v:.0} {}", units[u]) } else { format!("{v:.1} {}", units[u]) }
}

/// Đặt chuỗi vào lệnh shell trong dấu nháy đơn.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Có đáng báo không, và báo gì. `subsystem`, `devtype`: của thiết bị udev; `prop`: thuộc tính udev;
/// `size_bytes`: dung lượng (ổ đĩa); `devnode`: đường dẫn trong /dev (ổ đĩa).
pub fn classify(
    subsystem: &str,
    devtype: &str,
    prop: &dyn Fn(&str) -> Option<String>,
    size_bytes: Option<u64>,
    devnode: Option<&str>,
) -> Option<Found> {
    let is = |k: &str| prop(k).as_deref() == Some("1");
    match (subsystem, devtype) {
        ("usb", "usb_device") if is("ID_MTP_DEVICE") || is("ID_MEDIA_PLAYER") || is("ID_GPHOTO2") => {
            let camera = is("ID_GPHOTO2") && !is("ID_MTP_DEVICE");
            let name = prop("ID_MODEL")
                .map(|m| pretty(&m))
                .filter(|m| !m.is_empty())
                .or_else(|| prop("ID_MODEL_FROM_DATABASE"))
                .unwrap_or_else(|| if camera { "Camera".into() } else { "Phone".into() });
            Some(Found {
                summary: format!("{name} connected"),
                body: "Click to browse its files in Dolphin. If nothing shows up, unlock the phone and \
                       choose \u{201c}File transfer\u{201d} in its USB notification."
                    .into(),
                icons: if camera { &["camera-photo", "camera"] } else { &["smartphone", "phone", "pda"] },
                command: "dolphin mtp:/".into(),
            })
        }
        ("block", "partition" | "disk") => {
            let removable = prop("ID_BUS").as_deref() == Some("usb") || is("ID_DRIVE_FLASH_SD") || is("ID_DRIVE_MEDIA_FLASH_SD");
            if !removable || prop("ID_FS_USAGE").as_deref() != Some("filesystem") {
                return None;
            }
            let dev = devnode?;
            let label = prop("ID_FS_LABEL").map(|l| pretty(&l)).filter(|l| !l.is_empty());
            let model = prop("ID_MODEL").map(|m| pretty(&m)).filter(|m| !m.is_empty());
            let name = label.or(model).unwrap_or_else(|| "USB drive".into());
            let size = size_bytes.filter(|s| *s > 0).map(|s| format!(" ({})", human_size(s))).unwrap_or_default();
            // Gắn ổ (đã gắn thì lấy chỗ đang gắn), rồi mở bằng Dolphin.
            let q = shell_quote(dev);
            let command = format!(
                "p=$(udisksctl mount --no-user-interaction -b {q} 2>/dev/null | sed -n 's/^Mounted .* at //p' | sed 's/\\.$//'); \
                 [ -n \"$p\" ] || p=$(findmnt -nro TARGET {q} | head -n1); exec dolphin \"${{p:-/run/media}}\""
            );
            Some(Found {
                summary: format!("{name}{size} plugged in"),
                body: "Click to open it in Dolphin.".into(),
                icons: &["drive-removable-media-usb", "drive-removable-media", "media-removable"],
                command,
            })
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
    use smithay_client_toolkit::reexports::calloop::generic::Generic;
    use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, Mode, PostAction};

    use super::{Found, Launch, classify};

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
        let conn = zbus::blocking::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
        let commands: Arc<Mutex<HashMap<u32, String>>> = Arc::default();
        listen_clicks(&conn, commands.clone(), out)?;
        let mut finder = crate::icons::IconFinder::for_apps();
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
                                c.insert(id, found.command);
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

    /// Người dùng bấm thông báo (ActionInvoked): gửi lệnh mở về thanh bar.
    fn listen_clicks(conn: &zbus::blocking::Connection, commands: Arc<Mutex<HashMap<u32, String>>>, out: channel::Sender<Launch>) -> zbus::Result<()> {
        let rule = format!("type='signal',interface='{DEST}',member='ActionInvoked'");
        let iter = zbus::blocking::MessageIterator::for_match_rule(rule.as_str(), conn, Some(64))?;
        std::thread::spawn(move || {
            for msg in iter.flatten() {
                let Ok((id, _action)) = msg.body().deserialize::<(u32, String)>() else { continue };
                let command = commands.lock().ok().and_then(|c| c.get(&id).cloned());
                if let Some(command) = command {
                    if out.send(Launch { command }).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use imp::spawn;

/// Thuộc tính udev mẫu, cho test.
#[cfg(test)]
fn props(list: &[(&str, &str)]) -> HashMap<String, String> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(subsystem: &str, devtype: &str, p: &HashMap<String, String>, size: Option<u64>, node: Option<&str>) -> Option<Found> {
        classify(subsystem, devtype, &|k| p.get(k).cloned(), size, node)
    }

    #[test]
    fn phone_in_file_transfer_mode() {
        // Pixel 6a ở chế độ "MTP + gỡ lỗi" (thuộc tính udev thật trên máy).
        let p = props(&[
            ("ID_MODEL", "Pixel_6a"),
            ("ID_MODEL_FROM_DATABASE", "Nexus/Pixel Device (MTP + debug)"),
            ("ID_MTP_DEVICE", "1"),
            ("ID_MEDIA_PLAYER", "1"),
            ("ID_USB_INTERFACES", ":060101:ff4201:"),
        ]);
        let f = run("usb", "usb_device", &p, None, None).unwrap();
        assert_eq!(f.summary, "Pixel 6a connected");
        assert_eq!(f.command, "dolphin mtp:/");
        assert!(run("usb", "usb_interface", &p, None, None).is_none(), "chỉ báo một lần cho cả thiết bị");
    }

    #[test]
    fn ignores_mice_keyboards_and_adb_only_phones() {
        let mouse = props(&[("ID_MODEL", "Optical_Mouse"), ("ID_USB_INTERFACES", ":030102:")]);
        assert!(run("usb", "usb_device", &mouse, None, None).is_none());
        let adb_only = props(&[("ID_MODEL", "Pixel_6a"), ("ID_USB_INTERFACES", ":ff4201:")]);
        assert!(run("usb", "usb_device", &adb_only, None, None).is_none(), "chỉ sạc + gỡ lỗi: không báo");
    }

    #[test]
    fn usb_drive_partition() {
        let p = props(&[("ID_BUS", "usb"), ("ID_FS_USAGE", "filesystem"), ("ID_FS_LABEL", "KINGSTON"), ("ID_MODEL", "DataTraveler_3.0")]);
        let f = run("block", "partition", &p, Some(31_000_000_000), Some("/dev/sdb1")).unwrap();
        assert_eq!(f.summary, "KINGSTON (31.0 GB) plugged in");
        assert!(f.command.contains("udisksctl mount --no-user-interaction -b '/dev/sdb1'"));
        assert!(f.command.contains("exec dolphin"));
        // Ổ trong máy (NVMe, SATA) và phân vùng không có hệ thống tệp: không báo.
        let internal = props(&[("ID_BUS", "nvme"), ("ID_FS_USAGE", "filesystem")]);
        assert!(run("block", "partition", &internal, Some(1), Some("/dev/nvme0n1p2")).is_none());
        let raw = props(&[("ID_BUS", "usb"), ("ID_PART_TABLE_TYPE", "gpt")]);
        assert!(run("block", "disk", &raw, Some(1), Some("/dev/sdb")).is_none());
    }

    #[test]
    fn sizes_and_quoting() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(31_000_000_000), "31.0 GB");
        assert_eq!(human_size(256_060_514_304), "256 GB");
        assert_eq!(shell_quote("/dev/sd'x"), "'/dev/sd'\\''x'");
    }
}
