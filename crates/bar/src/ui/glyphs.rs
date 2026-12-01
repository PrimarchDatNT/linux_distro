//! Biểu tượng (ký tự Nerd Font) dùng ở nhiều chỗ của thanh bar: thanh bar, trung tâm điều khiển,
//! bảng mức, menu ứng dụng. Biểu tượng chỉ một chỗ dùng thì để ngay ở chỗ đó.

pub const I_WIFI: &str = "\u{f1eb}";
/// Wi-Fi đang tắt.
pub const I_WIFI_OFF: &str = "\u{f05aa}";
pub const I_BT: &str = "\u{f00af}";
pub const I_LOCK: &str = "\u{f023}";
pub const I_SEARCH: &str = "\u{f002}";
pub const I_SUN: &str = "\u{f05a8}";
/// Night Light (trăng và sao, Material Design).
pub const I_NIGHT: &str = "\u{f0594}";
/// Clipboard.
pub const I_CLIP: &str = "\u{f0ea}";
pub const I_MIC: &str = "\u{f130}";
pub const I_MIC_OFF: &str = "\u{f131}";
pub const I_MUSIC: &str = "\u{f001}";
/// Loa tắt tiếng (cũng dùng khi máy không có loa).
pub const I_MUTED: &str = "\u{f075f}";

// Phát nhạc.
pub const I_PLAY: &str = "\u{f04b}";
pub const I_PAUSE: &str = "\u{f04c}";
pub const I_STOP: &str = "\u{f04d}";
pub const I_NEXT: &str = "\u{f051}";
pub const I_PREV: &str = "\u{f048}";
pub const I_FORWARD: &str = "\u{f04e}";
pub const I_BACKWARD: &str = "\u{f04a}";

/// Biểu tượng cường độ sóng Wi-Fi (Material Design trong Nerd Font).
pub fn wifi_icon(signal: u8) -> &'static str {
    match signal {
        0..=24 => "\u{f091f}",
        25..=49 => "\u{f0922}",
        50..=74 => "\u{f0925}",
        _ => "\u{f0928}",
    }
}

/// Biểu tượng âm lượng.
pub fn volume_icon(volume: f32, muted: bool) -> &'static str {
    if muted {
        I_MUTED
    } else if volume <= 0.001 {
        "\u{f026}"
    } else if volume < 0.5 {
        "\u{f027}"
    } else {
        "\u{f028}"
    }
}

/// Biểu tượng pin theo mức.
pub fn battery_icon(percent: u8) -> &'static str {
    match percent {
        0..=12 => "\u{f244}",
        13..=37 => "\u{f243}",
        38..=62 => "\u{f242}",
        63..=87 => "\u{f241}",
        _ => "\u{f240}",
    }
}
