//! Hàng ô vuông nhỏ trên thanh bar lúc vừa vào phiên: mỗi ô là một phần bar phải đọc lúc mở (trạng
//! thái máy, khay ứng dụng, danh sách app, biểu tượng menu, lịch sử clipboard). Phần nào xong thì ô đó
//! sáng hẳn, các ô còn chờ có vệt sáng chạy qua; xong hết thì hàng ô sáng thêm một chút rồi tắt.

use std::time::Duration;

/// Các phần bar đọc lúc mở, theo thứ tự ô từ trái sang phải.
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

/// Số ô.
pub const PARTS: usize = 5;
/// Xong hết thì hàng ô còn hiện chừng này rồi mới tắt.
pub const HOLD: Duration = Duration::from_millis(400);
/// Quá chừng này mà còn phần chưa xong (D-Bus hỏng…) thì thôi, tắt.
pub const GIVE_UP: Duration = Duration::from_secs(60);
/// Thời gian vệt sáng chạy một lượt từ trái sang phải.
const SWEEP_SECS: f32 = 1.1;
/// Độ sáng của ô còn chờ khi vệt sáng không ở đó, và phần vệt sáng cộng thêm.
const DIM_LEVEL: f32 = 0.2;
const SWEEP_LEVEL: f32 = 0.55;

/// Các phần đã xong, tính theo thời gian từ lúc bar mở.
#[derive(Debug, Default)]
pub struct Startup {
    done: [bool; PARTS],
    finished_at: Option<Duration>,
}

impl Startup {
    /// Phần `part` đã xong, lúc `now`.
    pub fn mark(&mut self, part: Part, now: Duration) {
        self.done[part as usize] = true;
        if self.finished_at.is_none() && self.done.iter().all(|d| *d) {
            self.finished_at = Some(now);
        }
    }

    /// Lúc `now` còn hiện hàng ô không.
    pub fn visible(&self, now: Duration) -> bool {
        now < GIVE_UP && self.finished_at.is_none_or(|t| now < t + HOLD)
    }

    /// Độ sáng từng ô lúc `now` (0: lẫn vào nền thanh bar, 1: màu nhấn). Vệt sáng chạy từ một ô
    /// trống bên trái tới một ô trống bên phải, để lượt nào cũng vào và ra khỏi hàng ô từ từ.
    pub fn levels(&self, now: Duration) -> [f32; PARTS] {
        let span = PARTS as f32 + 2.0;
        let head = (now.as_secs_f32() / SWEEP_SECS).fract() * span - 1.0;
        std::array::from_fn(|i| {
            if self.done[i] {
                1.0
            } else {
                DIM_LEVEL + SWEEP_LEVEL * (1.0 - (head - i as f32).abs()).max(0.0)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn hides_shortly_after_everything_is_done() {
        let mut s = Startup::default();
        for part in [Part::System, Part::Tray, Part::Apps, Part::Clipboard] {
            s.mark(part, at(1000));
        }
        assert!(s.visible(at(5000)), "còn biểu tượng menu chưa xong");
        s.mark(Part::AppIcons, at(6000));
        assert!(s.visible(at(6000 + 399)));
        assert!(!s.visible(at(6000 + 400)));
        // đánh dấu lại không kéo dài thời gian hiện
        s.mark(Part::Apps, at(6300));
        assert!(!s.visible(at(6400)));
    }

    #[test]
    fn gives_up_when_a_part_never_finishes() {
        let s = Startup::default();
        assert!(s.visible(GIVE_UP - at(1)));
        assert!(!s.visible(GIVE_UP));
    }

    #[test]
    fn done_squares_are_lit_and_the_sweep_runs_left_to_right() {
        let mut s = Startup::default();
        s.mark(Part::Tray, at(0));
        let brightest = |ms: u64| {
            let l = s.levels(at(ms));
            assert_eq!(l[Part::Tray as usize], 1.0);
            assert!(l.iter().all(|v| (DIM_LEVEL..=1.0).contains(v)));
            (0..PARTS).filter(|&i| i != Part::Tray as usize).max_by(|&a, &b| l[a].total_cmp(&l[b])).unwrap()
        };
        let step = (SWEEP_SECS * 1000.0 / (PARTS as f32 + 2.0)) as u64;
        // vệt sáng ở ô đầu, rồi ô thứ ba, rồi ô cuối
        assert_eq!(brightest(step), 0);
        assert_eq!(brightest(3 * step), 2);
        assert_eq!(brightest(5 * step + 5), 4);
    }
}
