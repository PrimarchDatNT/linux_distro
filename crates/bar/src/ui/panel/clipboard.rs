//! Trang lịch sử clipboard của trung tâm điều khiển (mở bằng ô Clipboard hoặc Super+V): ô tìm, danh
//! sách mới nhất trước (chữ hoặc ảnh nhỏ), bấm một mục để đặt lại vào clipboard, nút × để xoá mục,
//! nút xoá hết (bấm hai lần).

use textrender::Renderer;
use ui_kit::palette::{ACCENT, DIM, FG, FIELD, HOVER, LINE, MUTED, RED, ROW_HOVER, SELECTED, TILE};

use crate::model::clipboard::{Content, History};
use crate::ui::glyphs::I_SEARCH;

use super::pages::back_title;
use super::*;

/// Số dòng thấy cùng lúc (còn lại cuộn chuột hoặc phím mũi tên).
pub const ROWS: usize = 8;
const ROW_H: f32 = 44.0;
const THUMB: f32 = 32.0;
const I_CLOSE: &str = ui_kit::lucide::X;

/// Đi lên / xuống `delta` mục trong danh sách `len` mục đã lọc; cuộn để mục đang chọn luôn thấy.
pub fn move_selection(ui: &mut Ui, len: usize, delta: i32) {
    if len == 0 {
        ui.clip_selected = 0;
        ui.clip_scroll = 0;
        return;
    }
    ui.clip_selected = (ui.clip_selected as i64 + delta as i64).clamp(0, len as i64 - 1) as usize;
    if ui.clip_selected < ui.clip_scroll {
        ui.clip_scroll = ui.clip_selected;
    } else if ui.clip_selected >= ui.clip_scroll + ROWS {
        ui.clip_scroll = ui.clip_selected + 1 - ROWS;
    }
}

/// Cuộn `delta` dòng (bánh xe chuột), không quá đầu, không quá cuối.
pub fn scroll(ui: &mut Ui, len: usize, delta: i32) {
    let max = len.saturating_sub(ROWS) as i64;
    ui.clip_scroll = (ui.clip_scroll as i64 + delta as i64).clamp(0, max) as usize;
}

pub(super) fn clipboard_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, clip: &History, available: bool, ui: &Ui) -> f32 {
    let top = back_title(p, r, b, "Clipboard");
    // Nút xoá hết, bấm hai lần.
    if available && !clip.items.is_empty() {
        let (label, bg, fg) = if ui.clip_confirm_clear {
            ("Click again to clear", RED, FG)
        } else if p.hovered(PanelHit::ClipClear) {
            ("Clear history", HOVER, FG)
        } else {
            ("Clear history", TILE, MUTED)
        };
        let w = p.measure(r, label, 12.0) + 22.0;
        let (x, y) = (WIDTH - PAD - w, PAD + 1.0);
        p.round_rect(x, y, w, 26.0, 13.0, bg);
        p.centered(r, label, 12.0, x + w / 2.0, y + 13.0, fg);
        p.region(x, y, w, 26.0, PanelHit::ClipClear);
    }
    let mut y = top;
    if !available {
        p.centered(r, "Clipboard history needs a newer compositor", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    }

    // Ô tìm: gõ khi bảng đang mở.
    let (fx, fw, fh) = (PAD, WIDTH - 2.0 * PAD, 34.0);
    p.round_rect(fx, y, fw, fh, 8.0, FIELD);
    let cy = y + fh / 2.0;
    p.centered(r, I_SEARCH, 14.0, fx + 16.0, cy, DIM);
    let tx = fx + 32.0;
    if ui.clip_query.is_empty() {
        p.text_mid(r, "Type to search", 13.0, tx, cy, DIM);
        p.round_rect(tx - 2.0, cy - 9.0, 1.5, 18.0, 0.0, ACCENT);
    } else {
        let shown = p.fit_trimmed(r, &ui.clip_query, 13.0, fw - 50.0);
        let w = p.text_mid(r, &shown, 13.0, tx, cy, FG);
        p.round_rect(tx + w + 1.0, cy - 9.0, 1.5, 18.0, 0.0, ACCENT);
    }
    y += fh + 8.0;

    let results = clip.filter(&ui.clip_query);
    if results.is_empty() {
        let msg = if clip.items.is_empty() { "Nothing copied yet" } else { "No matches" };
        p.centered(r, msg, 12.0, WIDTH / 2.0, y + 22.0, MUTED);
        y += 44.0;
    } else {
        let start = ui.clip_scroll.min(results.len().saturating_sub(1));
        let end = (start + ROWS).min(results.len());
        for (row, &i) in results[start..end].iter().enumerate() {
            row_view(p, r, b, y, i, clip, start + row == ui.clip_selected);
            y += ROW_H;
        }
        // Thanh cuộn mảnh khi danh sách dài hơn khung.
        if results.len() > ROWS {
            let list_h = ROWS as f32 * ROW_H;
            let h = (list_h * ROWS as f32 / results.len() as f32).max(24.0);
            let sy = y - list_h + (list_h - h) * start as f32 / (results.len() - ROWS) as f32;
            p.round_rect(WIDTH - PAD / 2.0 - 2.0, sy, 3.0, h, 1.5, LINE);
        }
    }
    p.centered(r, "Enter to copy  ·  Delete to remove  ·  Esc to close", 11.0, WIDTH / 2.0, y + 14.0, DIM);
    y + 26.0 + PAD - 6.0
}

/// Một mục: chữ (hai dòng đầu) hoặc ảnh nhỏ kèm cỡ ảnh; mục đầu là thứ đang trong clipboard.
fn row_view(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, clip: &History, selected: bool) {
    let entry = &clip.items[i];
    let (hit, del) = (PanelHit::ClipItem(i), PanelHit::ClipDelete(i));
    let hover = p.hovered(hit) || p.hovered(del);
    let (x, w) = (PAD - 6.0, WIDTH - 2.0 * PAD + 12.0);
    if selected {
        p.round_rect(x, y + 2.0, w, ROW_H - 4.0, 10.0, SELECTED);
    } else if hover {
        p.round_rect(x, y + 2.0, w, ROW_H - 4.0, 10.0, ROW_HOVER);
    }
    let cy = y + ROW_H / 2.0;
    let mut tx = PAD + 4.0;
    if let (Content::Image { .. }, Some(thumb)) = (&entry.content, &entry.thumb) {
        p.image(thumb, tx, cy - THUMB / 2.0, THUMB, 6.0, if selected { SELECTED } else if hover { ROW_HOVER } else { ui_kit::palette::SURFACE });
        tx += THUMB + 10.0;
    }
    // Bên phải: nút × khi rê chuột / đang chọn, dấu ✓ cho mục đang trong clipboard.
    let right = WIDTH - PAD - 2.0;
    let d = 26.0;
    if hover || selected {
        let bx = right - d;
        let on_del = p.hovered(del);
        if on_del {
            p.round_rect(bx, cy - d / 2.0, d, d, d / 2.0, HOVER);
        }
        p.centered(r, I_CLOSE, 13.0, bx + d / 2.0, cy, if on_del { FG } else { MUTED });
        p.region(bx, cy - d / 2.0, d, d, del);
    } else if i == 0 {
        p.right(r, I_CHECK, 13.0, right - 6.0, cy, ACCENT);
    }
    let max = right - d - 8.0 - tx;
    let (first, second) = entry.lines();
    let font: &mut Renderer = if i == 0 { &mut *b } else { &mut *r };
    let first = p.fit_trimmed(font, &first, 13.0, max);
    match second {
        Some(second) => {
            p.text_mid(font, &first, 13.0, tx, cy - 8.0, FG);
            let second = p.fit_trimmed(r, &second, 11.0, max);
            p.text_mid(r, &second, 11.0, tx, cy + 10.0, MUTED);
        }
        None => {
            p.text_mid(font, &first, 13.0, tx, cy, FG);
        }
    }
    p.region(x, y + 2.0, w, ROW_H - 4.0, hit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_stays_visible() {
        let mut ui = Ui::default();
        move_selection(&mut ui, 20, 9);
        assert_eq!((ui.clip_selected, ui.clip_scroll), (9, 2));
        move_selection(&mut ui, 20, -100);
        assert_eq!((ui.clip_selected, ui.clip_scroll), (0, 0));
        move_selection(&mut ui, 20, 100);
        assert_eq!((ui.clip_selected, ui.clip_scroll), (19, 12));
        scroll(&mut ui, 20, 5);
        assert_eq!(ui.clip_scroll, 12, "không cuộn quá cuối");
        scroll(&mut ui, 5, -1);
        assert_eq!(ui.clip_scroll, 0, "danh sách ngắn hơn khung: không cuộn");
        move_selection(&mut ui, 0, 1);
        assert_eq!((ui.clip_selected, ui.clip_scroll), (0, 0));
    }
}
