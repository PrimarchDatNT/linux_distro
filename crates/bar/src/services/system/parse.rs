//! Đọc kết quả của các công cụ hệ thống (`nmcli -t`, `bluetoothctl`, `wpctl`). Không chạy gì, có
//! test, chạy được trên mọi máy.

use crate::model::system::{Audio, Network};

/// Tách một dòng của `nmcli -t` theo dấu `:`; trong giá trị, `\:` là dấu hai chấm và `\\` là `\`.
pub fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.last_mut().expect("luôn có một ô").push(next);
                }
            }
            ':' => out.push(String::new()),
            c => out.last_mut().expect("luôn có một ô").push(c),
        }
    }
    out
}

/// `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list`: gộp các điểm phát cùng tên (giữ cái
/// mạnh nhất), bỏ mạng ẩn tên, mạng đang dùng đứng đầu rồi mạnh trước yếu sau.
pub fn parse_nmcli_wifi(text: &str, saved: &[String]) -> Vec<Network> {
    let mut list: Vec<Network> = Vec::new();
    for line in text.lines() {
        let f = split_terse(line);
        if f.len() < 4 || f[1].is_empty() {
            continue;
        }
        let net = Network {
            ssid: f[1].clone(),
            signal: f[2].trim().parse().unwrap_or(0),
            secure: !f[3].trim().is_empty() && f[3].trim() != "--",
            active: f[0].trim() == "*",
            saved: saved.contains(&f[1]),
        };
        match list.iter_mut().find(|n| n.ssid == net.ssid) {
            Some(n) => {
                n.active |= net.active;
                n.signal = n.signal.max(net.signal);
            }
            None => list.push(net),
        }
    }
    list.sort_by(|a, b| b.active.cmp(&a.active).then(b.signal.cmp(&a.signal)).then(a.ssid.cmp(&b.ssid)));
    list
}

/// `nmcli -t -f NAME,TYPE connection show`: tên các kết nối Wi-Fi đã lưu.
/// Card mạng theo `nmcli -t -f TYPE,STATE device`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetDevices {
    /// Có card Wi-Fi.
    pub wifi: bool,
    /// Có card mạng dây; `Some(true)` khi có card đang kết nối (kể cả do công cụ khác ngoài
    /// NetworkManager cấu hình, "connected (externally)"). Card NetworkManager không quản (veth của
    /// Docker…) không tính.
    pub wired: Option<bool>,
}

pub fn parse_nmcli_devices(text: &str) -> NetDevices {
    let mut d = NetDevices::default();
    for line in text.lines() {
        let f = split_terse(line);
        let (kind, state) = (f.first().map_or("", |s| s.trim()), f.get(1).map_or("", |s| s.trim()));
        match kind {
            "wifi" => d.wifi = true,
            "ethernet" if state != "unmanaged" => {
                let up = state == "connected" || state.starts_with("connected (");
                d.wired = Some(d.wired.unwrap_or(false) || up);
            }
            _ => {}
        }
    }
    d
}

pub fn parse_nmcli_saved(text: &str) -> Vec<String> {
    text.lines()
        .map(split_terse)
        .filter(|f| f.len() >= 2 && f[1] == "802-11-wireless")
        .map(|f| f[0].clone())
        .collect()
}

/// `bluetoothctl show`: Bluetooth đang bật không (`None` nếu không có bộ Bluetooth nào).
pub fn parse_bt_powered(text: &str) -> Option<bool> {
    text.lines().find_map(|l| l.trim().strip_prefix("Powered:")).map(|v| v.trim() == "yes")
}

/// `bluetoothctl devices [Paired|Connected]`: các dòng `Device AA:BB:CC:DD:EE:FF Tên`.
pub fn parse_bt_devices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("Device "))
        .filter_map(|rest| {
            let (mac, name) = rest.split_once(' ').unwrap_or((rest, ""));
            (mac.len() == 17).then(|| (mac.to_string(), if name.is_empty() { mac.to_string() } else { name.to_string() }))
        })
        .collect()
}

/// `bluetoothctl info MAC`: loại thiết bị (dòng `Icon:`).
pub fn parse_bt_icon(text: &str) -> String {
    text.lines().find_map(|l| l.trim().strip_prefix("Icon:")).map(|v| v.trim().to_string()).unwrap_or_default()
}

/// `wpctl get-volume @DEFAULT_AUDIO_SINK@`: ví dụ `Volume: 0.45 [MUTED]`.
pub fn parse_wpctl(text: &str) -> Option<Audio> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let mut parts = rest.split_whitespace();
    let volume = parts.next()?.parse().ok()?;
    Some(Audio { volume, muted: rest.contains("[MUTED]") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_split_handles_escapes() {
        assert_eq!(split_terse(r"*:Cafe\: Free:40:WPA2"), vec!["*", "Cafe: Free", "40", "WPA2"]);
        assert_eq!(split_terse(r":a\\b::"), vec!["", r"a\b", "", ""]);
    }

    #[test]
    fn nmcli_devices() {
        // Desktop cắm dây, có cả USB Wi-Fi đang kết nối.
        let desktop = "ethernet:connected\nwifi:connected\ntun:connected (externally)\nloopback:connected (externally)\n";
        assert_eq!(parse_nmcli_devices(desktop), NetDevices { wifi: true, wired: Some(true) });
        // Laptop chưa cắm dây.
        let laptop = "ethernet:unavailable\nwifi:connected\ntun:connected (externally)\n";
        assert_eq!(parse_nmcli_devices(laptop), NetDevices { wifi: true, wired: Some(false) });
        // veth của Docker (không quản) không phải card mạng dây; mạng dây do systemd-networkd cấu hình thì có.
        assert_eq!(parse_nmcli_devices("ethernet:unmanaged\n"), NetDevices { wifi: false, wired: None });
        assert_eq!(parse_nmcli_devices("ethernet:connected (externally)\n").wired, Some(true));
        assert_eq!(parse_nmcli_devices("ethernet:connecting (getting IP configuration)\n").wired, Some(false));
        assert_eq!(parse_nmcli_devices(""), NetDevices::default());
    }

    #[test]
    fn nmcli_wifi_list() {
        let saved = parse_nmcli_saved("Nhà:802-11-wireless\nWired connection 1:802-3-ethernet\nlo:loopback\n");
        assert_eq!(saved, vec!["Nhà"]);
        let text = ":Hàng xóm:70:WPA2\n*:Nhà:82:WPA2 WPA3\n:Nhà:40:WPA2\n:Cafe\\: Free:55:\n::90:WPA2\n:Quán:55:--\n";
        let list = parse_nmcli_wifi(text, &saved);
        let names: Vec<&str> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, vec!["Nhà", "Hàng xóm", "Cafe: Free", "Quán"]);
        assert!(list[0].active && list[0].saved && list[0].secure && list[0].signal == 82);
        assert!(!list[2].secure && !list[3].secure, "không mã hoá");
    }

    #[test]
    fn bluetoothctl_output() {
        assert_eq!(parse_bt_powered("Controller 00:11 (public)\n\tPowered: yes\n\tDiscoverable: no\n"), Some(true));
        assert_eq!(parse_bt_powered("No default controller available\n"), None);
        let devs = parse_bt_devices("Device AA:BB:CC:DD:EE:01 Sony WH-1000XM5\nDevice AA:BB:CC:DD:EE:02 AA-BB-CC\n[CHG] rác\n");
        assert_eq!(devs[0], ("AA:BB:CC:DD:EE:01".to_string(), "Sony WH-1000XM5".to_string()));
        assert_eq!(devs.len(), 2);
        assert_eq!(parse_bt_icon("Device AA\n\tName: X\n\tIcon: audio-headset\n\tPaired: yes\n"), "audio-headset");
    }

    #[test]
    fn wpctl_volume() {
        assert_eq!(parse_wpctl("Volume: 0.45\n"), Some(Audio { volume: 0.45, muted: false }));
        assert_eq!(parse_wpctl("Volume: 1.20 [MUTED]\n"), Some(Audio { volume: 1.2, muted: true }));
        assert_eq!(parse_wpctl("lỗi"), None);
    }
}
