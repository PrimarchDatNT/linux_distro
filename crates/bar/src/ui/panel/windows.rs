//! Trang Windows: mọi cửa sổ của desktop đang xem (bấm phải vào nút `‹ N` / `N ›` của dải tab khi
//! thanh bar hết chỗ):
//! biểu tượng, tên app, tiêu đề cửa sổ, PID; bấm để chuyển tới, nút × để đóng.

use std::collections::HashMap;

use textrender::Renderer;
use ui_kit::Icon;
use ui_kit::palette::{accent, DIM, FG, HOVER, MUTED, RAISE, ROW_HOVER, SELECTED};

use super::pages::back_title;
use super::*;

const ROW_H: f32 = 44.0;
const ICON: f32 = 22.0;
/// Hiện tối đa chừng này dòng (bảng không dài quá màn hình).
const MAX_ROWS: usize = 18;

pub(super) fn windows_page(
    p: &mut PanelPainter,
    r: &mut Renderer,
    b: &mut Renderer,
    state: &ipc::State,
    names: &HashMap<String, String>,
    icons: &HashMap<String, Option<Icon>>,
) -> f32 {
    let mut y = back_title(p, r, b, &format!("Desktop {} windows", state.desk));
    let wins: Vec<&ipc::WindowInfo> = state.current().collect();
    if wins.is_empty() {
        p.centered(r, "No windows on this desktop", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    }
    for win in wins.iter().take(MAX_ROWS) {
        let (hit, close) = (PanelHit::Window(win.id), PanelHit::WindowClose(win.id));
        let focused = state.focused == Some(win.id);
        let hover = p.hovered(hit) || p.hovered(close);
        let (x, w) = (PAD - 6.0, WIDTH - 2.0 * PAD + 12.0);
        if focused {
            p.round_rect(x, y + 2.0, w, ROW_H - 4.0, 10.0, SELECTED);
        } else if hover {
            p.round_rect(x, y + 2.0, w, ROW_H - 4.0, 10.0, ROW_HOVER);
        }
        let cy = y + ROW_H / 2.0;
        let name = crate::model::apps::app_display_name(&win.app_id, names);
        let ix = PAD + 2.0;
        match icons.get(&win.app_id).and_then(Option::as_ref) {
            Some(icon) => p.icon(icon, ix, cy - ICON / 2.0, ICON),
            None => {
                let letter: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
                p.round_rect(ix, cy - ICON / 2.0, ICON, ICON, 5.0, RAISE);
                p.centered(r, &letter, 12.0, ix + ICON / 2.0, cy, FG);
            }
        }
        // Bên phải: nút × khi rê chuột, không thì PID.
        let right = WIDTH - PAD - 2.0;
        let d = 26.0;
        let text_end = if hover {
            let bx = right - d;
            if p.hovered(close) {
                p.round_rect(bx, cy - d / 2.0, d, d, d / 2.0, HOVER);
            }
            let color = if p.hovered(close) { FG } else { MUTED };
            p.centered(r, ui_kit::lucide::X, 13.0, bx + d / 2.0, cy, color);
            p.region(bx, cy - d / 2.0, d, d, close);
            bx - 6.0
        } else if let Some(pid) = win.pid {
            let label = pid.to_string();
            let lw = p.measure(r, &label, 10.0);
            p.right(r, &label, 10.0, right, cy, DIM);
            right - lw - 10.0
        } else {
            right
        };
        let tx = ix + ICON + 10.0;
        let max = text_end - tx;
        let font: &mut Renderer = if focused { &mut *b } else { &mut *r };
        let first = p.fit_trimmed(font, &name, 13.0, max);
        let color = if win.minimized { DIM } else { FG };
        if win.title.is_empty() {
            p.text_mid(font, &first, 13.0, tx, cy, color);
        } else {
            p.text_mid(font, &first, 13.0, tx, cy - 8.0, color);
            let title = p.fit_trimmed(r, &win.title, 11.0, max);
            p.text_mid(r, &title, 11.0, tx, cy + 10.0, MUTED);
        }
        if focused {
            p.round_rect(x + 2.0, cy - 8.0, 3.0, 16.0, 1.5, accent());
        }
        p.region(x, y + 2.0, w, ROW_H - 4.0, hit);
        y += ROW_H;
    }
    if wins.len() > MAX_ROWS {
        let more = format!("…and {} more (Alt+Tab to reach them)", wins.len() - MAX_ROWS);
        p.centered(r, &more, 11.0, WIDTH / 2.0, y + 12.0, DIM);
        y += 24.0;
    }
    y + PAD - 4.0
}
