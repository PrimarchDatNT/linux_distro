//! Trạng thái máy cho thanh bar và trung tâm điều khiển: Wi-Fi, Bluetooth, âm lượng, độ sáng, pin;
//! và những việc người dùng bấm. Đọc và đổi trạng thái thật là việc của `services::system`.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// Mọi thứ trung tâm điều khiển hiển thị. Phần nào `None` là máy không có (không có card Wi-Fi,
/// không có Bluetooth, không có pin…) hoặc thiếu công cụ để đọc.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct System {
    pub wifi: Option<Wifi>,
    /// Mạng dây: `None` nếu máy không có card mạng dây (hoặc không có NetworkManager), `Some(true)`
    /// khi đang kết nối.
    pub wired: Option<bool>,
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

/// Trạng thái mẫu, cho ảnh xem trước và cho chế độ thử (`TRE_FAKE_SYSTEM=1`).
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
        // Laptop chưa cắm dây: thanh bar hiện Wi-Fi.
        wired: Some(false),
        wifi: Some(Wifi {
            enabled: true,
            networks: vec![
                net("Home 5G", 84, true, true, true),
                net("Corner Cafe", 61, false, false, false),
                net("TP-Link_5G", 47, true, false, false),
                net("Office", 30, true, false, true),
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
