//! Biểu tượng (ký tự font Lucide, xem [`ui_kit::lucide`]) dùng ở nhiều chỗ của thanh bar: thanh bar,
//! trung tâm điều khiển, bảng mức, menu ứng dụng. Biểu tượng chỉ một chỗ dùng thì để ngay ở chỗ đó.

use ui_kit::lucide;

pub const I_WIFI: &str = lucide::WIFI;
/// Wi-Fi đang tắt.
pub const I_WIFI_OFF: &str = lucide::WIFI_OFF;
/// Mạng dây.
pub const I_WIRED: &str = lucide::ETHERNET_PORT;
pub const I_BT: &str = lucide::BLUETOOTH;
pub const I_LOCK: &str = lucide::LOCK;
pub const I_SEARCH: &str = lucide::SEARCH;
pub const I_SUN: &str = lucide::SUN;
/// Night Light (trăng và sao).
pub const I_NIGHT: &str = lucide::MOON_STAR;
pub const I_CLIP: &str = lucide::CLIPBOARD;
pub const I_MIC: &str = lucide::MIC;
pub const I_MIC_OFF: &str = lucide::MIC_OFF;
pub const I_MUSIC: &str = lucide::MUSIC;
/// Loa tắt tiếng (cũng dùng khi máy không có loa).
pub const I_MUTED: &str = lucide::VOLUME_X;
/// Đang sạc.
pub const I_BOLT: &str = lucide::ZAP;

// Phát nhạc.
pub const I_PLAY: &str = lucide::PLAY;
pub const I_PAUSE: &str = lucide::PAUSE;
pub const I_STOP: &str = lucide::SQUARE;
pub const I_NEXT: &str = lucide::SKIP_FORWARD;
pub const I_PREV: &str = lucide::SKIP_BACK;
pub const I_FORWARD: &str = lucide::FAST_FORWARD;
pub const I_BACKWARD: &str = lucide::REWIND;

/// Biểu tượng cường độ sóng Wi-Fi: số vạch sóng theo cường độ. Chưa đủ vạch thì vẽ [`I_WIFI`] màu
/// mờ bên dưới (xem [`wifi_partial`]) để vẫn thấy hình biểu tượng, như GNOME.
pub fn wifi_icon(signal: u8) -> &'static str {
    match signal {
        0..=24 => lucide::WIFI_ZERO,
        25..=49 => lucide::WIFI_LOW,
        50..=74 => lucide::WIFI_HIGH,
        _ => lucide::WIFI,
    }
}

/// Biểu tượng Wi-Fi chưa đủ vạch sóng.
pub fn wifi_partial(icon: &str) -> bool {
    [lucide::WIFI_ZERO, lucide::WIFI_LOW, lucide::WIFI_HIGH].contains(&icon)
}

/// Biểu tượng âm lượng.
pub fn volume_icon(volume: f32, muted: bool) -> &'static str {
    if muted {
        I_MUTED
    } else if volume <= 0.001 {
        lucide::VOLUME
    } else if volume < 0.5 {
        lucide::VOLUME_1
    } else {
        lucide::VOLUME_2
    }
}

/// Biểu tượng pin theo mức (rỗng, một, hai, ba vạch).
pub fn battery_icon(percent: u8) -> &'static str {
    match percent {
        0..=12 => lucide::BATTERY,
        13..=45 => lucide::BATTERY_LOW,
        46..=79 => lucide::BATTERY_MEDIUM,
        _ => lucide::BATTERY_FULL,
    }
}
