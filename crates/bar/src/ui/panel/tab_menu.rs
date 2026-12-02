//! Menu của một tab cửa sổ (bấm phải vào tab, kể cả tab chỉ còn biểu tượng), như menu của thanh tác
//! vụ KDE: tên app, PID và tiêu đề cửa sổ (đọc được cả khi tab đã thu gọn), chuyển sang desktop
//! khác, thu nhỏ (cửa sổ tự do ở Desktop 3), đóng, đóng mọi cửa sổ của app.

use textrender::Renderer;
use ui_kit::palette::{DIM, FG, MUTED, RAISE, RED, ROW_HOVER};

use super::*;

const ROW_H: f32 = 32.0;
const PAD_M: f32 = 8.0;
const ICON: f32 = 20.0;

/// Biểu tượng kiểu xếp cửa sổ của từng desktop (như nút desktop trên thanh bar).
fn desk_icon(desk: u8) -> &'static str {
    match desk {
        1 => lucide::APP_WINDOW,
        2 => lucide::COLUMNS_2,
        _ => lucide::COPY,
    }
}

pub(super) fn tab_menu(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, extra: &Extra, ui: &Ui) -> f32 {
    let w = MENU_WIDTH;
    let Some(win) = ui.tab_menu.and_then(|id| extra.state.windows.iter().find(|w| w.id == id)) else {
        p.centered(r, "This window is gone", 12.0, w / 2.0, PAD_M + 20.0, MUTED);
        return PAD_M + 44.0;
    };
    let name = crate::model::apps::app_display_name(&win.app_id, extra.names);
    // Đầu menu: biểu tượng, tên app · PID, tiêu đề cửa sổ.
    let mut y = PAD_M + 4.0;
    let ix = PAD_M + 6.0;
    let cy = y + 18.0;
    match extra.icons.get(&win.app_id).and_then(Option::as_ref) {
        Some(icon) => p.icon(icon, ix, cy - ICON / 2.0, ICON),
        None => {
            let letter: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
            p.round_rect(ix, cy - ICON / 2.0, ICON, ICON, 5.0, RAISE);
            p.centered(r, &letter, 11.0, ix + ICON / 2.0, cy, FG);
        }
    }
    let tx = ix + ICON + 10.0;
    let max = w - tx - PAD_M - 4.0;
    let head = match win.pid {
        Some(pid) => format!("{name} · {pid}"),
        None => name.clone(),
    };
    let head = p.fit_trimmed(b, &head, 13.0, max);
    if win.title.is_empty() {
        p.text_mid(b, &head, 13.0, tx, cy, FG);
    } else {
        p.text_mid(b, &head, 13.0, tx, cy - 8.0, FG);
        let title = p.fit_trimmed(r, &win.title, 11.0, max);
        p.text_mid(r, &title, 11.0, tx, cy + 10.0, MUTED);
    }
    y += 40.0;
    separator(p, y);
    y += 6.0;

    // Chuyển sang desktop khác; thu nhỏ (chỉ cửa sổ tự do ở Desktop 3).
    for desk in (1..=3u8).filter(|d| *d != win.desk) {
        y = row(p, r, y, desk_icon(desk), &format!("Move to Desktop {desk}"), TabAction::MoveTo(desk), FG);
    }
    if win.desk == 3 && !win.minimized {
        y = row(p, r, y, lucide::MINUS, "Minimize", TabAction::Minimize, FG);
    }
    y += 2.0;
    separator(p, y);
    y += 6.0;
    y = row(p, r, y, lucide::X, "Close", TabAction::Close, RED);
    let same = extra.state.windows.iter().filter(|w| w.app_id == win.app_id).count();
    if same > 1 {
        y = row(p, r, y, lucide::X, &format!("Close all {same} {name} windows"), TabAction::CloseApp, RED);
    }
    y + PAD_M
}

fn separator(p: &mut PanelPainter, y: f32) {
    let k = p.scale;
    let t = k.round().max(1.0) as u32;
    p.canvas.fill_rect((PAD_M * k).round() as i32, (y * k).round() as i32, ((MENU_WIDTH - 2.0 * PAD_M) * k).round() as u32, t, ui_kit::palette::LINE);
}

/// Một mục: biểu tượng và chữ; rê chuột thì tô nền (mục đóng thì chữ đỏ).
fn row(p: &mut PanelPainter, r: &mut Renderer, y: f32, icon: &str, label: &str, action: TabAction, hover_color: textrender::Rgb) -> f32 {
    let hit = PanelHit::TabMenu(action);
    let hovered = p.hovered(hit);
    let (x, w) = (PAD_M - 2.0, MENU_WIDTH - 2.0 * PAD_M + 4.0);
    if hovered {
        p.round_rect(x, y, w, ROW_H, 8.0, ROW_HOVER);
    }
    let cy = y + ROW_H / 2.0;
    let color = if hovered { hover_color } else { FG };
    p.centered(r, icon, 13.0, PAD_M + 14.0, cy, if hovered { hover_color } else { DIM });
    let label = p.fit_trimmed(r, label, 13.0, MENU_WIDTH - PAD_M - 38.0 - PAD_M);
    p.text_mid(r, &label, 13.0, PAD_M + 32.0, cy, color);
    p.region(x, y, w, ROW_H, hit);
    y + ROW_H
}
