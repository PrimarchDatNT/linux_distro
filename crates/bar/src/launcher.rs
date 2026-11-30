//! Menu ứng dụng: ô tìm kiếm ở trên, danh sách app (biểu tượng, tên, loại app) bên dưới. Gõ để lọc,
//! mũi tên để chọn, Enter để mở. Vẽ bằng CPU như trung tâm điều khiển; app.rs lo bề mặt và phím.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;
use std::ops::Range;

use textrender::{Canvas, Renderer, Rgb};

use crate::desktop::{App, search};
use crate::draw::{ACCENT, DIM, FG, Fonts, LINE, MUTED};
use crate::panel::{BG, TRACK};
use crate::traymodel::{Icon, draw_icon};

/// Cỡ bảng (pixel logic).
pub const WIDTH: f32 = 560.0;
const PAD: f32 = 12.0;
const SEARCH_H: f32 = 44.0;
const ROW_H: f32 = 52.0;
/// Số dòng app thấy cùng lúc.
pub const ROWS: usize = 7;
const LIST_Y: f32 = PAD + SEARCH_H + 8.0;
pub const HEIGHT: f32 = LIST_Y + ROWS as f32 * ROW_H + PAD;
pub const RADIUS: f32 = 16.0;
/// Cỡ biểu tượng app.
pub const ICON: f32 = 32.0;

const FIELD: Rgb = [0x1b, 0x1b, 0x1b];
const SELECTED: Rgb = [0x34, 0x34, 0x34];
const HOVER: Rgb = [0x2c, 0x2c, 0x2c];
const I_SEARCH: &str = "\u{f002}";

/// Trạng thái của menu đang mở.
#[derive(Default, Debug, PartialEq)]
pub struct Launcher {
    pub query: String,
    /// Chỉ số trong danh sách app, theo thứ tự hiện.
    pub results: Vec<usize>,
    /// Vị trí đang chọn trong `results`.
    pub selected: usize,
    /// Dòng đầu tiên đang thấy.
    pub scroll: usize,
    /// Vị trí con trỏ chuột đang rê lên.
    pub hover: Option<usize>,
}

impl Launcher {
    /// Lọc lại theo từ khoá hiện tại; chọn app khớp nhất.
    pub fn refresh(&mut self, apps: &[App], counts: &HashMap<String, u32>) {
        self.results = search(apps, &self.query, counts);
        self.selected = 0;
        self.scroll = 0;
        self.hover = None;
    }

    /// Chọn lên/xuống `delta` dòng, cuộn theo để luôn thấy dòng đang chọn.
    pub fn move_by(&mut self, delta: i32) {
        let Some(last) = self.results.len().checked_sub(1) else { return };
        self.selected = (self.selected as i64 + delta as i64).clamp(0, last as i64) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + ROWS {
            self.scroll = self.selected + 1 - ROWS;
        }
    }

    /// Cuộn danh sách `delta` dòng (bánh xe chuột).
    pub fn scroll_by(&mut self, delta: i32) {
        let max = self.results.len().saturating_sub(ROWS);
        self.scroll = (self.scroll as i64 + delta as i64).clamp(0, max as i64) as usize;
    }

    /// Các vị trí trong `results` đang thấy.
    pub fn visible(&self) -> Range<usize> {
        self.scroll..(self.scroll + ROWS).min(self.results.len())
    }

    /// Vị trí trong `results` ở toạ độ `y` (pixel logic) của bảng.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        if y < LIST_Y {
            return None;
        }
        let i = self.scroll + ((y - LIST_Y) / ROW_H) as usize;
        self.visible().contains(&i).then_some(i)
    }
}

/// Cắt bớt chữ cho vừa `max` (pixel logic), thêm "…".
fn fit(r: &mut Renderer, text: &str, size: f32, max: f32, k: f32) -> String {
    if r.measure(text, size * k) / k <= max {
        return text.to_string();
    }
    let mut s = text.to_string();
    while s.pop().is_some() {
        let t = format!("{}…", s.trim_end());
        if r.measure(&t, size * k) / k <= max {
            return t;
        }
    }
    "…".into()
}

/// Đường chân chữ để chữ cỡ `size` nằm giữa quanh `cy` (pixel logic).
fn baseline(r: &Renderer, size: f32, cy: f32, k: f32) -> f32 {
    let lm = r.font().line_metrics(size * k);
    (cy * k + (lm.ascent - lm.descent) / 2.0) / k
}

fn text(c: &mut Canvas, r: &mut Renderer, s: &str, size: f32, x: f32, cy: f32, color: Rgb, k: f32) -> f32 {
    let base = baseline(r, size, cy, k);
    c.draw_text_with(r, s, size * k, (x * k).round(), (base * k).round(), color) / k
}

/// Vẽ menu ở tỉ lệ `k` (ảnh chưa bo góc; xem `panel::to_argb_rounded_r`). `icons`: biểu tượng đã
/// đọc theo tên (`None`: không tìm thấy).
#[allow(clippy::too_many_arguments)]
pub fn draw(fonts: &mut Fonts, apps: &[App], l: &Launcher, icons: &HashMap<String, Option<Icon>>, k: f32) -> Canvas {
    let mut c = Canvas::new((WIDTH * k).round() as u32, (HEIGHT * k).round() as u32, BG);
    let r = &mut fonts.regular;
    // Ô tìm kiếm.
    let (fx, fy, fw) = (PAD, PAD, WIDTH - 2.0 * PAD);
    c.fill_round_rect(fx * k, fy * k, fw * k, SEARCH_H * k, 10.0 * k, FIELD);
    let cy = fy + SEARCH_H / 2.0;
    text(&mut c, r, I_SEARCH, 15.0, fx + 14.0, cy, MUTED, k);
    let tx = fx + 44.0;
    if l.query.is_empty() {
        c.fill_round_rect(tx * k, (cy - 10.0) * k, 2.0 * k, 20.0 * k, 1.0 * k, ACCENT);
        text(&mut c, r, "Tìm ứng dụng…", 15.0, tx + 6.0, cy, DIM, k);
    } else {
        let shown = fit(r, &l.query, 15.0, fw - 60.0, k);
        let w = text(&mut c, r, &shown, 15.0, tx, cy, FG, k);
        c.fill_round_rect((tx + w + 2.0) * k, (cy - 10.0) * k, 2.0 * k, 20.0 * k, 1.0 * k, ACCENT);
    }
    // Danh sách.
    if l.results.is_empty() {
        let msg = "Không tìm thấy ứng dụng nào";
        let w = r.measure(msg, 13.0 * k) / k;
        text(&mut c, r, msg, 13.0, (WIDTH - w) / 2.0, LIST_Y + ROWS as f32 * ROW_H / 2.0, MUTED, k);
        return c;
    }
    for (row, i) in l.visible().enumerate() {
        let app = &apps[l.results[i]];
        let y = LIST_Y + row as f32 * ROW_H;
        let bg = if i == l.selected {
            Some(SELECTED)
        } else if l.hover == Some(i) {
            Some(HOVER)
        } else {
            None
        };
        if let Some(bg) = bg {
            c.fill_round_rect(PAD * k, (y + 2.0) * k, (WIDTH - 2.0 * PAD) * k, (ROW_H - 4.0) * k, 10.0 * k, bg);
        }
        let (ix, iy) = (PAD + 12.0, y + (ROW_H - ICON) / 2.0);
        match icons.get(&app.icon).and_then(Option::as_ref) {
            Some(icon) => draw_icon(&mut c, icon, (ix * k).round() as i32, (iy * k).round() as i32, (ICON * k).round() as u32),
            None => {
                c.fill_round_rect(ix * k, iy * k, ICON * k, ICON * k, 8.0 * k, TRACK);
                let letter: String = app.name.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
                let w = r.measure(&letter, 15.0 * k) / k;
                text(&mut c, r, &letter, 15.0, ix + (ICON - w) / 2.0, iy + ICON / 2.0, FG, k);
            }
        }
        let nx = ix + ICON + 12.0;
        let max = WIDTH - nx - PAD - 14.0;
        let cy = y + ROW_H / 2.0;
        let sub = app.subtitle();
        let name = fit(r, &app.name, 14.0, max, k);
        text(&mut c, r, &name, 14.0, nx, if sub.is_empty() { cy } else { cy - 8.0 }, FG, k);
        if !sub.is_empty() {
            let sub = fit(r, sub, 12.0, max, k);
            text(&mut c, r, &sub, 12.0, nx, cy + 10.0, MUTED, k);
        }
    }
    // Thanh cuộn mảnh khi danh sách dài hơn khung.
    let n = l.results.len();
    if n > ROWS {
        let list_h = ROWS as f32 * ROW_H;
        let h = (list_h * ROWS as f32 / n as f32).max(24.0);
        let y = LIST_Y + (list_h - h) * l.scroll as f32 / (n - ROWS) as f32;
        c.fill_round_rect((WIDTH - PAD / 2.0 - 2.0) * k, y * k, 3.0 * k, h * k, 1.5 * k, LINE);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::sample_apps;

    #[test]
    fn selection_moves_and_scrolls_to_stay_visible() {
        let mut apps = sample_apps();
        apps.extend(sample_apps().into_iter().map(|mut a| {
            a.id.push('2');
            a.name.push_str(" 2");
            a
        }));
        let mut l = Launcher::default();
        l.refresh(&apps, &HashMap::new());
        assert_eq!(l.results.len(), 18);
        assert_eq!(l.visible(), 0..ROWS);
        l.move_by(ROWS as i32);
        assert_eq!((l.selected, l.scroll), (ROWS, 1), "đi quá dòng cuối thì cuộn xuống");
        l.move_by(-100);
        assert_eq!((l.selected, l.scroll), (0, 0));
        l.move_by(100);
        assert_eq!(l.selected, 17);
        assert_eq!(l.visible(), 11..18);
        l.scroll_by(-3);
        assert_eq!(l.scroll, 8);
        l.scroll_by(100);
        assert_eq!(l.scroll, 11, "không cuộn quá cuối");
        // Vị trí chuột → dòng.
        assert_eq!(l.row_at(LIST_Y + 0.5 * ROW_H), Some(11));
        assert_eq!(l.row_at(LIST_Y - 1.0), None, "ô tìm kiếm không phải dòng nào");
        // Gõ từ khoá thì chọn lại từ đầu.
        l.query = "steam".into();
        l.refresh(&apps, &HashMap::new());
        assert_eq!((l.selected, l.scroll, l.results.len()), (0, 0, 2));
        assert_eq!(apps[l.results[l.selected]].name, "Steam");
        l.query = "zzz".into();
        l.refresh(&apps, &HashMap::new());
        assert!(l.results.get(l.selected).is_none());
        l.move_by(1);
        assert_eq!(l.selected, 0, "danh sách rỗng thì đứng yên");
    }
}
