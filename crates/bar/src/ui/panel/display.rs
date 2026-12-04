//! Trang Display: mỗi màn hình một nhóm (tỉ lệ − / +, tần số quét, độ phân giải), như System
//! Settings → Display của KDE. Đổi chế độ xong thì hiện hộp "Keep / Revert" đếm ngược (compositor tự
//! quay lại khi hết giờ).

use textrender::Renderer;
use ui_kit::palette::{accent, DIM, FG, HOVER, LINE, MUTED, on_accent, RED, TILE, TRACK};

use crate::model::display::{self, MAX_SCALE, MIN_SCALE};

use super::pages::back_title;
use super::*;

/// Chiều cao một dòng độ phân giải.
const ROW_H: f32 = 30.0;

pub(super) fn display_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, outputs: &[ipc::OutputInfo], ui: &Ui) -> f32 {
    let mut y = back_title(p, r, b, "Display");
    if let Some(secs) = ui.display_confirm {
        y = confirm_box(p, r, b, y, secs);
    }
    if outputs.is_empty() {
        p.centered(r, "Loading displays…", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    }
    for (i, o) in outputs.iter().enumerate() {
        if i > 0 {
            p.separator(y + 2.0);
            y += 14.0;
        }
        y = output_section(p, r, b, y, i, o, ui.display_confirm.is_some());
    }
    if let Some(err) = &ui.display_error {
        let text = p.fit(r, err, 11.0, WIDTH - 2.0 * PAD);
        p.centered(r, &text, 11.0, WIDTH / 2.0, y + 12.0, RED);
        y += 26.0;
    }
    y + PAD
}

/// Hộp "Keep these display settings?" với nút Revert, Keep.
fn confirm_box(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, secs: u32) -> f32 {
    let (x, w, h) = (PAD - 2.0, WIDTH - 2.0 * PAD + 4.0, 84.0);
    p.round_rect(x, y, w, h, 12.0, TILE);
    p.text_mid(b, "Keep these display settings?", 13.0, x + 12.0, y + 18.0, FG);
    let left = format!("Reverting in {secs} s");
    p.text_mid(r, &left, 11.0, x + 12.0, y + 36.0, MUTED);
    let bw = 84.0;
    let by = y + h - 12.0 - 30.0;
    let keep_x = x + w - 12.0 - bw;
    let revert_x = keep_x - 8.0 - bw;
    let revert_bg = if p.hovered(PanelHit::DisplayRevert) { HOVER } else { LINE };
    p.round_rect(revert_x, by, bw, 30.0, 8.0, revert_bg);
    p.centered(b, "Revert", 12.0, revert_x + bw / 2.0, by + 15.0, FG);
    p.region(revert_x, by, bw, 30.0, PanelHit::DisplayRevert);
    p.round_rect(keep_x, by, bw, 30.0, 8.0, accent());
    p.centered(b, "Keep", 12.0, keep_x + bw / 2.0, by + 15.0, on_accent());
    p.region(keep_x, by, bw, 30.0, PanelHit::DisplayKeep);
    y + h + 12.0
}

/// Một màn hình: tên, tỉ lệ, tần số quét, độ phân giải. `waiting`: đang chờ giữ / quay lại (không
/// cho đổi tiếp chế độ).
fn output_section(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, o: &ipc::OutputInfo, waiting: bool) -> f32 {
    // Tên màn hình và cổng.
    let cy = y + 12.0;
    p.centered(r, lucide::MONITOR, 15.0, PAD + 10.0, cy, FG);
    let port_w = p.measure(r, &o.name, 11.0);
    p.right(r, &o.name, 11.0, WIDTH - PAD, cy, DIM);
    let name = p.fit(b, display::title(o), 13.0, WIDTH - 2.0 * PAD - 30.0 - port_w - 10.0);
    p.text_mid(b, &name, 13.0, PAD + 30.0, cy, FG);
    let mut y = y + 30.0;

    // Tỉ lệ: − 150% +.
    let cy = y + 16.0;
    p.text_mid(r, "Scale", 12.0, PAD + 2.0, cy, MUTED);
    let d = 30.0;
    let plus_x = WIDTH - PAD - d;
    let label_w = 56.0;
    let minus_x = plus_x - label_w - d;
    for (hit, icon, x, enabled) in [
        (PanelHit::DisplayScale(i, false), lucide::MINUS, minus_x, o.scale > MIN_SCALE + 1e-9),
        (PanelHit::DisplayScale(i, true), lucide::PLUS, plus_x, o.scale < MAX_SCALE - 1e-9),
    ] {
        let bg = if enabled && p.hovered(hit) { HOVER } else { TILE };
        p.round_rect(x, cy - d / 2.0, d, d, d / 2.0, bg);
        p.centered(r, icon, 14.0, x + d / 2.0, cy, if enabled { FG } else { DIM });
        if enabled {
            p.region(x, cy - d / 2.0, d, d, hit);
        }
    }
    p.centered(b, &display::scale_label(o.scale), 13.0, minus_x + d + label_w / 2.0, cy, FG);
    y += 40.0;

    if o.modes.is_empty() {
        let note = p.fit(r, "Resolution follows the window when TRE runs nested", 11.0, WIDTH - 2.0 * PAD);
        p.text_mid(r, &note, 11.0, PAD + 2.0, y + 8.0, DIM);
        return y + 22.0;
    }

    // Tần số quét ở độ phân giải đang dùng: các nút nhỏ, xuống dòng khi hết chỗ.
    p.text_mid(r, "Refresh rate", 12.0, PAD + 2.0, y + 8.0, MUTED);
    y += 22.0;
    let mut x = PAD;
    let chip_h = 28.0;
    for mhz in display::current_rates(o) {
        let label = display::rate_label(mhz);
        let w = p.measure(r, &label, 12.0) + 22.0;
        if x + w > WIDTH - PAD {
            x = PAD;
            y += chip_h + 6.0;
        }
        let current = display::is_current_rate(o, mhz);
        let hit = PanelHit::DisplayRate(i, mhz);
        let (bg, fg) = match (current, !waiting && p.hovered(hit)) {
            (true, _) => (accent(), on_accent()),
            (false, true) => (HOVER, FG),
            (false, false) => (TRACK, FG),
        };
        p.round_rect(x, y, w, chip_h, chip_h / 2.0, bg);
        p.centered(r, &label, 12.0, x + w / 2.0, y + chip_h / 2.0, fg);
        if !current && !waiting {
            p.region(x, y, w, chip_h, hit);
        }
        x += w + 6.0;
    }
    y += chip_h + 12.0;

    // Độ phân giải, lớn nhất trước.
    p.text_mid(r, "Resolution", 12.0, PAD + 2.0, y + 8.0, MUTED);
    y += 22.0;
    for res in display::resolutions(o) {
        let hit = PanelHit::DisplayResolution(i, res.width, res.height);
        if !res.current && !waiting && p.hovered(hit) {
            p.round_rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, ROW_H, 8.0, TILE);
        }
        let cy = y + ROW_H / 2.0;
        let font: &mut Renderer = if res.current { &mut *b } else { &mut *r };
        let text = format!("{} × {}", res.width, res.height);
        p.text_mid(font, &text, 13.0, PAD + 4.0, cy, if res.current { accent() } else { FG });
        let mut right = WIDTH - PAD - 2.0;
        if res.current {
            let w = p.measure(r, I_CHECK, 14.0);
            p.right(r, I_CHECK, 14.0, right, cy, accent());
            right -= w + 10.0;
        }
        // Tần số cao nhất ở độ phân giải này, kèm: chế độ màn hình đề nghị, hay lớn hơn tấm nền
        // (màn hình tự thu nhỏ, không nét hơn).
        let mut note = display::rate_label(res.rates[0]);
        if res.preferred {
            note = format!("Recommended · {note}");
        } else if res.scaled {
            note = format!("Scaled by display · {note}");
        }
        p.right(r, &note, 11.0, right, cy, DIM);
        if !res.current && !waiting {
            p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, ROW_H, hit);
        }
        y += ROW_H;
    }
    y + 4.0
}
