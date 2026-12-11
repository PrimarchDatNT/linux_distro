//! Biểu tượng Lucide của giao diện: ký tự của font `lucide.ttf` (xem [`textrender::LUCIDE_FONT_FILE`]),
//! vẽ như chữ bằng `Renderer` của [`crate::fonts`]. Tên hằng theo tên biểu tượng trong Lucide, xem hình
//! ở <https://lucide.dev/icons/>; mã ký tự lấy từ `font/codepoints.json` của gói `lucide-static` cùng
//! phiên bản với font trong gói của distro.

// Mạng, Bluetooth.
pub const WIFI: &str = "\u{e1ae}";
pub const WIFI_HIGH: &str = "\u{e5f7}";
pub const WIFI_LOW: &str = "\u{e5f8}";
pub const WIFI_ZERO: &str = "\u{e5f9}";
pub const WIFI_OFF: &str = "\u{e1af}";
/// Mạng (sơ đồ ba máy nối nhau): mạng dây.
pub const NETWORK: &str = "\u{e125}";
pub const BLUETOOTH: &str = "\u{e05c}";

// Âm thanh, màn hình.
pub const VOLUME_2: &str = "\u{e1ab}";
pub const VOLUME_1: &str = "\u{e1aa}";
pub const VOLUME: &str = "\u{e1a9}";
pub const VOLUME_X: &str = "\u{e1ac}";
pub const MIC: &str = "\u{e118}";
pub const MIC_OFF: &str = "\u{e119}";
pub const MUSIC: &str = "\u{e122}";
pub const SUN: &str = "\u{e178}";
pub const MOON_STAR: &str = "\u{e410}";
pub const MONITOR: &str = "\u{e11d}";

// Pin.
pub const BATTERY_FULL: &str = "\u{e055}";
pub const BATTERY_MEDIUM: &str = "\u{e057}";
pub const BATTERY_LOW: &str = "\u{e056}";
pub const BATTERY: &str = "\u{e053}";
pub const ZAP: &str = "\u{e1b4}";

// Phát nhạc.
pub const PLAY: &str = "\u{e13c}";
pub const PAUSE: &str = "\u{e12e}";
pub const SQUARE: &str = "\u{e167}";
pub const SKIP_BACK: &str = "\u{e15f}";
pub const SKIP_FORWARD: &str = "\u{e160}";
pub const REWIND: &str = "\u{e147}";
pub const FAST_FORWARD: &str = "\u{e0bd}";

// Nguồn.
pub const LOCK: &str = "\u{e10b}";
pub const MONITOR_OFF: &str = "\u{e1dc}";
pub const LOG_OUT: &str = "\u{e10e}";
pub const MOON: &str = "\u{e11e}";
pub const ROTATE_CW: &str = "\u{e149}";
pub const POWER: &str = "\u{e140}";
pub const USER: &str = "\u{e19f}";

// Cửa sổ, desktop.
pub const APP_WINDOW: &str = "\u{e426}";
pub const COLUMNS_2: &str = "\u{e098}";
pub const COPY: &str = "\u{e09e}";
pub const MINUS: &str = "\u{e11c}";
pub const PLUS: &str = "\u{e13d}";
pub const X: &str = "\u{e1b2}";

// Thiết bị Bluetooth.
pub const HEADPHONES: &str = "\u{e0f1}";
pub const KEYBOARD: &str = "\u{e284}";
pub const MOUSE: &str = "\u{e28e}";
pub const GAMEPAD_2: &str = "\u{e0df}";
pub const SMARTPHONE: &str = "\u{e163}";
pub const LAPTOP: &str = "\u{e1cd}";

// Chung.
pub const SEARCH: &str = "\u{e151}";
pub const CLIPBOARD: &str = "\u{e085}";
pub const CHECK: &str = "\u{e06c}";
pub const CHEVRON_LEFT: &str = "\u{e06e}";
pub const CHEVRON_RIGHT: &str = "\u{e06f}";
pub const REFRESH_CW: &str = "\u{e145}";
pub const CIRCLE: &str = "\u{e076}";
pub const CIRCLE_DOT: &str = "\u{e345}";
pub const STAR: &str = "\u{e176}";
pub const QR_CODE: &str = "\u{e1df}";
pub const PENCIL: &str = "\u{e1f9}";
pub const FILE: &str = "\u{e0c0}";

// Theo dõi hiệu năng (tre-perf).
pub const SAVE: &str = "\u{e14d}";
pub const ACTIVITY: &str = "\u{e038}";
pub const PALETTE: &str = "\u{e1dd}";

/// Mọi biểu tượng ở trên (để kiểm tra font có đủ).
pub const ALL: [&str; 63] = [
    WIFI, WIFI_HIGH, WIFI_LOW, WIFI_ZERO, WIFI_OFF, NETWORK, BLUETOOTH, VOLUME_2, VOLUME_1, VOLUME, VOLUME_X, MIC,
    MIC_OFF, MUSIC, SUN, MOON_STAR, MONITOR, PLUS, BATTERY_FULL, BATTERY_MEDIUM, BATTERY_LOW, BATTERY, ZAP, PLAY, PAUSE,
    SQUARE, SKIP_BACK, SKIP_FORWARD, REWIND, FAST_FORWARD, LOCK, MONITOR_OFF, LOG_OUT, MOON, ROTATE_CW, POWER, USER,
    APP_WINDOW, COLUMNS_2, COPY, MINUS, X, HEADPHONES, KEYBOARD, MOUSE, GAMEPAD_2, SMARTPHONE, LAPTOP,
    SEARCH, CLIPBOARD, CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, REFRESH_CW, CIRCLE, CIRCLE_DOT, STAR, QR_CODE, PENCIL,
    FILE, SAVE, ACTIVITY, PALETTE,
];

#[cfg(test)]
mod tests {
    use textrender::{Font, LUCIDE_FONT_FILE};

    #[test]
    fn font_has_every_icon() {
        let Some(font) = Font::find(LUCIDE_FONT_FILE) else {
            eprintln!("Không có {LUCIDE_FONT_FILE}: bỏ qua");
            return;
        };
        for icon in super::ALL {
            let ch = icon.chars().next().unwrap();
            assert!(icon.chars().count() == 1 && font.has_char(ch), "lucide.ttf không có U+{:X}", ch as u32);
        }
    }
}
