//! Thiết bị vừa cắm (điện thoại, máy ảnh, USB, thẻ nhớ): nhận ra từ thuộc tính udev thiết bị nào
//! đáng báo, báo gì, bấm thông báo thì chạy lệnh gì. Nghe udev và gửi thông báo ở
//! `services::devices`.
//!
//! Điện thoại, máy ảnh mở bằng Dolphin (đọc MTP qua KIO, trình quản lý tệp khác thường không đọc
//! được). USB, thẻ nhớ mở bằng trình quản lý tệp mặc định của desktop (`xdg-open`: trong phiên TRE
//! đọc `~/.config/tre-mimeapps.list` trước `mimeapps.list`).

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
    /// App mà lệnh mở ra.
    pub opener: Opener,
}

/// App mở thiết bị khi bấm thông báo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    /// Dolphin (điện thoại, máy ảnh: `mtp:/`).
    Dolphin,
    /// Trình quản lý tệp mặc định cho thư mục (`inode/directory`).
    Folders,
}

/// Lệnh mở app khi bấm thông báo: chuyển cho compositor chạy (`ipc::Command::Launch`).
/// `app_ids`: tên nhận dạng cửa sổ của app đó.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub command: String,
    pub app_ids: Vec<String>,
}

const DOLPHIN_IDS: [&str; 2] = ["org.kde.dolphin", "dolphin"];

/// Tên app Dolphin để compositor nhận ra cửa sổ của nó.
pub fn dolphin_ids() -> Vec<String> {
    DOLPHIN_IDS.iter().map(|s| s.to_string()).collect()
}

/// Tên nhận dạng cửa sổ của trình quản lý tệp mặc định, từ tên file .desktop mà
/// `xdg-mime query default inode/directory` trả về (`tre-filemanager.desktop` → `tre-filemanager`,
/// `org.kde.dolphin.desktop` → `org.kde.dolphin`). Không biết thì coi là Dolphin.
pub fn folder_app_ids(default_desktop_id: Option<&str>) -> Vec<String> {
    let id = default_desktop_id.map(str::trim).and_then(|d| d.strip_suffix(".desktop")).filter(|d| !d.is_empty());
    match id {
        Some(id) => vec![id.to_string()],
        None => dolphin_ids(),
    }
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
                opener: Opener::Dolphin,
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
            // Gắn ổ (đã gắn thì lấy chỗ đang gắn), rồi mở bằng trình quản lý tệp mặc định.
            let q = shell_quote(dev);
            let command = format!(
                "p=$(udisksctl mount --no-user-interaction -b {q} 2>/dev/null | sed -n 's/^Mounted .* at //p' | sed 's/\\.$//'); \
                 [ -n \"$p\" ] || p=$(findmnt -nro TARGET {q} | head -n1); exec xdg-open \"${{p:-/run/media}}\""
            );
            Some(Found {
                summary: format!("{name}{size} plugged in"),
                body: "Click to open it.".into(),
                icons: &["drive-removable-media-usb", "drive-removable-media", "media-removable"],
                command,
                opener: Opener::Folders,
            })
        }
        _ => None,
    }
}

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
        assert_eq!(f.opener, Opener::Dolphin, "MTP: trình quản lý tệp khác thường không đọc được");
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
        assert!(f.command.contains("exec xdg-open \"${p:-/run/media}\""), "mở bằng trình quản lý tệp mặc định");
        assert_eq!(f.opener, Opener::Folders);
        // Ổ trong máy (NVMe, SATA) và phân vùng không có hệ thống tệp: không báo.
        let internal = props(&[("ID_BUS", "nvme"), ("ID_FS_USAGE", "filesystem")]);
        assert!(run("block", "partition", &internal, Some(1), Some("/dev/nvme0n1p2")).is_none());
        let raw = props(&[("ID_BUS", "usb"), ("ID_PART_TABLE_TYPE", "gpt")]);
        assert!(run("block", "disk", &raw, Some(1), Some("/dev/sdb")).is_none());
    }

    #[test]
    fn default_folder_app_ids() {
        assert_eq!(folder_app_ids(Some("tre-filemanager.desktop\n")), vec!["tre-filemanager"]);
        assert_eq!(folder_app_ids(Some("org.kde.dolphin.desktop")), vec!["org.kde.dolphin"]);
        assert_eq!(folder_app_ids(None), dolphin_ids(), "không biết app mặc định: Dolphin");
        assert_eq!(folder_app_ids(Some("")), dolphin_ids());
    }

    #[test]
    fn sizes_and_quoting() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(31_000_000_000), "31.0 GB");
        assert_eq!(human_size(256_060_514_304), "256 GB");
        assert_eq!(shell_quote("/dev/sd'x"), "'/dev/sd'\\''x'");
    }
}
