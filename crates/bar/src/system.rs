//! Trạng thái máy cho thanh bar và trung tâm điều khiển: Wi-Fi, Bluetooth, âm lượng, độ sáng, pin;
//! và những việc người dùng bấm. Trên Linux, `backend` chạy công cụ của hệ thống (`nmcli`,
//! `bluetoothctl`, `wpctl`, logind) ở một luồng riêng; module này chỉ có mô hình và phần đọc kết quả
//! của các công cụ đó (có test, chạy được trên mọi máy).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// Mọi thứ trung tâm điều khiển hiển thị. Phần nào `None` là máy không có (không có card Wi-Fi,
/// không có Bluetooth, không có pin…) hoặc thiếu công cụ để đọc.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct System {
    pub wifi: Option<Wifi>,
    pub bluetooth: Option<Bluetooth>,
    pub audio: Option<Audio>,
    /// Micro mặc định đang tắt tiếng; `None` nếu không có micro.
    pub mic_muted: Option<bool>,
    /// Độ sáng màn hình, 0 tới 1.
    pub brightness: Option<f32>,
    /// Mức thật lớn nhất của đèn nền (`max_brightness`), để bước độ sáng khớp các mức thật; 0 nếu
    /// không biết.
    pub backlight_max: u64,
    pub battery: Option<Battery>,
    /// Việc đang làm, ví dụ "Đang kết nối tới Nhà…".
    pub busy: Option<String>,
    /// Kết quả việc vừa làm; `true` là lỗi.
    pub message: Option<(String, bool)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub enabled: bool,
    /// Mạng tìm thấy, mạnh nhất trước (mạng đang dùng luôn đứng đầu).
    pub networks: Vec<Network>,
}

impl Wifi {
    pub fn active(&self) -> Option<&Network> {
        self.networks.iter().find(|n| n.active)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub ssid: String,
    /// Cường độ sóng, 0 tới 100.
    pub signal: u8,
    pub secure: bool,
    pub active: bool,
    /// Đã lưu mật khẩu (kết nối lại không cần hỏi).
    pub saved: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    pub powered: bool,
    pub scanning: bool,
    /// Thiết bị đã ghép đôi trước, rồi tới thiết bị mới tìm thấy.
    pub devices: Vec<BtDevice>,
}

impl Bluetooth {
    pub fn connected(&self) -> impl Iterator<Item = &BtDevice> {
        self.devices.iter().filter(|d| d.connected)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    /// Loại thiết bị theo BlueZ: "audio-headset", "input-keyboard", "phone"…
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Audio {
    /// Âm lượng, 0 tới 1 (có thể quá 1 nếu đã khuếch đại).
    pub volume: f32,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
}

/// Việc người dùng bấm trong trung tâm điều khiển.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    SetWifi(bool),
    ScanWifi,
    ConnectWifi { ssid: String, password: Option<String> },
    DisconnectWifi,
    SetBluetooth(bool),
    ScanBluetooth,
    ConnectBt(String),
    DisconnectBt(String),
    /// Ghép đôi, tin cậy rồi kết nối một thiết bị mới.
    PairBt(String),
    SetVolume(f32),
    ToggleMute,
    SetMute(bool),
    SetMicMute(bool),
    SetBrightness(f32),
    Suspend,
    Reboot,
    PowerOff,
}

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

/// Trạng thái mẫu, cho ảnh xem trước và cho chế độ thử (`LINUX_DISTRO_FAKE_SYSTEM=1`).
pub fn sample() -> System {
    let net = |ssid: &str, signal, secure, active, saved| Network { ssid: ssid.into(), signal, secure, active, saved };
    let dev = |mac: &str, name: &str, icon: &str, paired, connected| BtDevice {
        mac: mac.into(),
        name: name.into(),
        icon: icon.into(),
        paired,
        connected,
    };
    System {
        wifi: Some(Wifi {
            enabled: true,
            networks: vec![
                net("Nhà Tầng 3", 84, true, true, true),
                net("Cafe Phố Cổ", 61, false, false, false),
                net("TP-Link_5G", 47, true, false, false),
                net("Văn phòng", 30, true, false, true),
            ],
        }),
        bluetooth: Some(Bluetooth {
            powered: true,
            scanning: false,
            devices: vec![
                dev("AA:BB:CC:DD:EE:01", "Sony WH-1000XM5", "audio-headset", true, true),
                dev("AA:BB:CC:DD:EE:02", "Keychron K3", "input-keyboard", true, false),
                dev("AA:BB:CC:DD:EE:03", "iPhone", "phone", false, false),
            ],
        }),
        audio: Some(Audio { volume: 0.62, muted: false }),
        mic_muted: Some(false),
        brightness: Some(0.45),
        backlight_max: 0,
        battery: Some(Battery { percent: 87, charging: true, full: false }),
        busy: None,
        message: None,
    }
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
