//! Alt+Tab: chuyển sang cửa sổ dùng gần nhất, như Windows, KDE, GNOME.
//!
//! Bấm Alt+Tab một lần rồi thả là về cửa sổ vừa dùng trước đó; bấm lại là quay về cửa sổ ban đầu.
//! Giữ Alt và bấm Tab nhiều lần thì lùi dần về các cửa sổ dùng lâu hơn, Shift+Tab đi ngược lại.
//! Mỗi lần bấm Tab cửa sổ được chọn ngay (không có bảng chọn), thả Alt là chốt.

use crate::WinId;

#[derive(Clone, Debug, Default)]
pub struct Switcher {
    /// Các cửa sổ theo lần được chọn, gần nhất trước.
    recent: Vec<WinId>,
    /// Lượt Alt+Tab đang diễn ra (đang giữ Alt).
    run: Option<Run>,
}

#[derive(Clone, Debug)]
struct Run {
    /// Thứ tự lúc bắt đầu lượt, không đổi trong lúc giữ Alt.
    order: Vec<WinId>,
    at: usize,
}

impl Switcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Đang giữ Alt sau khi bấm Tab.
    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Cửa sổ `id` đang được chọn. Trong lượt Alt+Tab thì bỏ qua, để thứ tự đứng yên tới khi thả Alt.
    pub fn focused(&mut self, id: WinId) {
        if self.run.is_none() {
            self.promote(id);
        }
    }

    /// Cửa sổ đã đóng.
    /// Cửa sổ dùng gần nhất trong `wins` (chưa từng chọn cái nào thì cái đầu).
    pub fn most_recent(&self, wins: &[WinId]) -> Option<WinId> {
        wins.iter().copied().min_by_key(|id| self.recent.iter().position(|w| w == id).unwrap_or(usize::MAX))
    }

    pub fn forget(&mut self, id: WinId) {
        self.recent.retain(|&w| w != id);
    }

    /// Một lần bấm Tab. `wins`: các cửa sổ của desktop đang xem; `current`: cửa sổ đang chọn;
    /// `step`: 1 là Tab, -1 là Shift+Tab. Trả về cửa sổ cần chọn.
    pub fn step(&mut self, wins: &[WinId], current: Option<WinId>, step: isize) -> Option<WinId> {
        // Lượt mới, hoặc danh sách đã đổi giữa chừng (đổi desktop, cửa sổ mở / đóng): xếp lại.
        let same = self.run.as_ref().is_some_and(|r| {
            r.order.len() == wins.len() && wins.iter().all(|w| r.order.contains(w))
        });
        if !same {
            let mut order = wins.to_vec();
            // Sắp ổn định: cửa sổ chưa từng được chọn giữ thứ tự tab, xếp sau cùng.
            order.sort_by_key(|id| self.recent.iter().position(|w| w == id).unwrap_or(usize::MAX));
            let at = current.and_then(|c| order.iter().position(|&w| w == c)).unwrap_or(0);
            self.run = Some(Run { order, at });
        }
        let run = self.run.as_mut()?;
        let n = run.order.len() as isize;
        if n == 0 {
            return None;
        }
        run.at = (run.at as isize + step).rem_euclid(n) as usize;
        Some(run.order[run.at])
    }

    /// Thả Alt: kết thúc lượt, cửa sổ đang chọn thành cửa sổ dùng gần nhất.
    pub fn finish(&mut self, current: Option<WinId>) {
        if self.run.take().is_some() {
            if let Some(id) = current {
                self.promote(id);
            }
        }
    }

    fn promote(&mut self, id: WinId) {
        if self.recent.first() != Some(&id) {
            self.recent.retain(|&w| w != id);
            self.recent.insert(0, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chọn lần lượt các cửa sổ, cái cuối là đang chọn.
    fn used(ids: &[WinId]) -> Switcher {
        let mut s = Switcher::new();
        for &id in ids {
            s.focused(id);
        }
        s
    }

    #[test]
    fn most_recent_among_some_windows() {
        let s = used(&[1, 4, 2, 3]);
        assert_eq!(s.most_recent(&[1, 4, 2]), Some(2));
        assert_eq!(s.most_recent(&[1, 9]), Some(1));
        assert_eq!(s.most_recent(&[8, 9]), Some(8), "chưa chọn cái nào: cái đầu");
        assert_eq!(s.most_recent(&[]), None);
    }

    #[test]
    fn one_press_goes_back_to_the_previous_window_and_again_returns() {
        let wins = [1, 2, 3, 4];
        let mut s = used(&[1, 4, 2, 3]); // 3 đang chọn, trước đó là 2
        assert_eq!(s.step(&wins, Some(3), 1), Some(2));
        s.finish(Some(2));
        s.focused(2);
        assert_eq!(s.step(&wins, Some(2), 1), Some(3));
        s.finish(Some(3));
    }

    #[test]
    fn holding_alt_walks_back_in_history_and_shift_walks_forward() {
        let wins = [1, 2, 3, 4];
        let mut s = used(&[1, 4, 2, 3]); // gần nhất: 3, 2, 4, 1
        assert_eq!(s.step(&wins, Some(3), 1), Some(2));
        // Lúc đang giữ Alt, compositor báo cửa sổ vừa chọn: thứ tự không được đổi.
        s.focused(2);
        assert_eq!(s.step(&wins, Some(2), 1), Some(4));
        s.focused(4);
        assert_eq!(s.step(&wins, Some(4), 1), Some(1));
        assert_eq!(s.step(&wins, Some(1), 1), Some(3)); // vòng lại
        assert_eq!(s.step(&wins, Some(3), -1), Some(1));
        s.finish(Some(1));
        // Thả Alt: 1 thành gần nhất, 3 là cái trước đó.
        assert_eq!(s.step(&wins, Some(1), 1), Some(3));
    }

    #[test]
    fn windows_never_focused_come_last_in_tab_order() {
        let wins = [5, 6, 7];
        let mut s = used(&[7]);
        assert_eq!(s.step(&wins, Some(7), 1), Some(5));
        assert_eq!(s.step(&wins, Some(5), 1), Some(6));
    }

    #[test]
    fn only_windows_of_the_current_desktop_and_rebuilds_when_the_list_changes() {
        let mut s = used(&[1, 2, 9, 3]); // 9 ở desktop khác
        assert_eq!(s.step(&[1, 2, 3], Some(3), 1), Some(2));
        // Cửa sổ 2 đóng giữa lượt: xếp lại theo danh sách mới.
        s.forget(2);
        assert_eq!(s.step(&[1, 3], Some(3), 1), Some(1));
    }

    #[test]
    fn empty_and_single() {
        let mut s = Switcher::new();
        assert_eq!(s.step(&[], None, 1), None);
        s.finish(None);
        assert_eq!(s.step(&[8], Some(8), 1), Some(8));
    }
}
