//! Spinner trên thanh bar lúc vừa vào phiên, chờ các phần bar phải đọc lúc mở (trạng thái máy, khay
//! ứng dụng, danh sách app, biểu tượng menu, lịch sử clipboard): đúng spinner `dots` của ora / npm
//! (⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏), các chấm vẽ thẳng (không cần font có chữ braille). Xong hết thì tắt.

use std::time::Duration;

/// Các phần bar đọc lúc mở.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Mạng, Bluetooth, âm lượng, pin (`services::system`).
    System,
    /// Khay ứng dụng chạy nền (`services::tray`).
    Tray,
    /// Danh sách app (file .desktop).
    Apps,
    /// Biểu tượng của menu ứng dụng (tìm trước trong theme).
    AppIcons,
    /// Lịch sử clipboard.
    Clipboard,
}

const PARTS: usize = 5;
/// Các khung của spinner `dots` (ora, cli-spinners): ⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏, mỗi khung là phần sau
/// U+2800 của chữ braille, bit thứ i = chấm thứ i + 1 có hiện.
pub const FRAMES: [u8; 10] = [0x0b, 0x19, 0x39, 0x38, 0x3c, 0x34, 0x26, 0x27, 0x07, 0x0f];
/// Vị trí (cột, hàng) của chấm braille 1 tới 6 (bit 0 tới 5): cột trái 1-2-3, cột phải 4-5-6.
pub const DOTS: [(u8, u8); 6] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)];
/// Mỗi khung 80 ms, như spinner `dots`.
pub const STEP: Duration = Duration::from_millis(80);
/// Bar đọc xong trước lúc này (đĩa đã nóng) thì không hiện spinner, khỏi nháy lên một khung rồi tắt.
const SHOW_AFTER: Duration = Duration::from_millis(300);
/// Quá chừng này mà còn phần chưa xong (D-Bus hỏng…) thì thôi, tắt.
pub const GIVE_UP: Duration = Duration::from_secs(60);

/// Các phần đã xong.
#[derive(Debug, Default)]
pub struct Startup {
    done: [bool; PARTS],
}

impl Startup {
    pub fn mark(&mut self, part: Part) {
        self.done[part as usize] = true;
    }

    /// Lúc `now` (tính từ lúc bar mở) còn chờ (chưa xong hết, chưa quá `GIVE_UP`).
    pub fn pending(&self, now: Duration) -> bool {
        !self.done.iter().all(|d| *d) && now < GIVE_UP
    }

    /// Lúc `now` còn hiện spinner không.
    pub fn visible(&self, now: Duration) -> bool {
        self.pending(now) && now >= SHOW_AFTER
    }

    /// Khung spinner lúc `now`: các chấm đang sáng, theo bit của chữ braille (xem [`DOTS`]).
    pub fn dots(now: Duration) -> u8 {
        FRAMES[(now.as_millis() / STEP.as_millis()) as usize % FRAMES.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn shows_only_while_loading_takes_a_while() {
        let mut s = Startup::default();
        assert!(!s.visible(at(200)), "chưa tới 0,3 giây: chưa hiện");
        assert!(s.visible(at(300)));
        for part in [Part::System, Part::Tray, Part::Apps, Part::Clipboard] {
            s.mark(part);
        }
        assert!(s.visible(at(5000)), "còn biểu tượng menu chưa xong");
        s.mark(Part::AppIcons);
        assert!(!s.visible(at(5000)));
        assert!(!Startup::default().visible(GIVE_UP), "quá một phút thì thôi");
    }

    #[test]
    fn frames_are_the_ora_dots_spinner() {
        let glyphs: String = FRAMES.iter().map(|&b| char::from_u32(0x2800 + b as u32).unwrap()).collect();
        assert_eq!(glyphs, "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏");
        assert_eq!(Startup::dots(at(0)), 0x0b);
        assert_eq!(Startup::dots(at(80 * 3 + 40)), 0x38);
        assert_eq!(Startup::dots(at(80 * 10)), 0x0b, "hết một vòng");
        // Chỉ dùng chấm 1 tới 6 (lưới 2×3).
        assert!(FRAMES.iter().all(|b| b & 0xc0 == 0));
    }
}
