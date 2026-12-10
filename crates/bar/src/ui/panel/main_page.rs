//! Trang chính của trung tâm điều khiển: ô Wi-Fi / Bluetooth / Night Light / Clipboard / Display, nút Accent, thanh trượt
//! âm lượng / độ sáng, pin, ô "đang phát", app chạy nền, lịch tháng, nút nguồn.


use chrono::{Datelike, NaiveDate};
use textrender::Renderer;
use ui_kit::palette::{accent, CONTROL, DIM, FG, HOVER, MUTED, on_accent, RED, TILE, TRACK};

use crate::model::player::{Playback, Player};
use crate::model::system::{Audio, System};
use crate::model::tray::{Status, TrayItem};
use crate::ui::glyphs::{
    I_BT, I_CLIP, I_MUSIC, I_NEXT, I_NIGHT, I_PAUSE, I_PLAY, I_PREV, I_SUN, I_WIFI, battery_icon, volume_icon,
};


use super::*;
use crate::model::calendar::{month_grid, shifted_month};

/// Chiều cao ô "đang phát".
const MEDIA_H: f32 = 64.0;

#[allow(clippy::too_many_arguments)]
pub(super) fn main_page(
    p: &mut PanelPainter,
    r: &mut Renderer,
    b: &mut Renderer,
    sys: &System,
    tray: &[TrayItem],
    player: Option<&Player>,
    extra: &Extra,
    ui: &Ui,
    today: NaiveDate,
) -> f32 {
    let mut y = PAD;
    // Hai ô Wi-Fi và Bluetooth.
    let tw = (WIDTH - 2.0 * PAD - 10.0) / 2.0;
    let wifi_sub = match &sys.wifi {
        None => "Unavailable".to_string(),
        Some(w) if !w.enabled => "Off".into(),
        Some(w) => w.active().map_or("Not connected".into(), |n| n.ssid.clone()),
    };
    // Ô Wi-Fi luôn hiện đủ vạch sóng: cường độ sóng đã có trên thanh bar và trong danh sách mạng.
    let wifi_on = sys.wifi.as_ref().is_some_and(|w| w.enabled);
    tile(p, r, b, PAD, y, tw, I_WIFI, "Wi-Fi", &wifi_sub, wifi_on, sys.wifi.is_some(), PanelHit::WifiToggle, PanelHit::WifiOpen);
    let bt_sub = match &sys.bluetooth {
        None => "Unavailable".to_string(),
        Some(bt) if !bt.powered => "Off".into(),
        Some(bt) => {
            let names: Vec<&str> = bt.connected().map(|d| d.name.as_str()).collect();
            if names.is_empty() { "On".into() } else { names.join(", ") }
        }
    };
    let bt_on = sys.bluetooth.as_ref().is_some_and(|b| b.powered);
    tile(p, r, b, PAD + tw + 10.0, y, tw, I_BT, "Bluetooth", &bt_sub, bt_on, sys.bluetooth.is_some(), PanelHit::BtToggle, PanelHit::BtOpen);
    y += 58.0 + 10.0;
    // Night Light và Clipboard.
    let night = extra.night;
    let night_sub = super::pages::night_status(night);
    tile(p, r, b, PAD, y, tw, I_NIGHT, "Night Light", &night_sub, night.enabled && night.available, night.available, PanelHit::NightToggle, PanelHit::NightOpen);
    let clip_sub = if !extra.clip_available {
        "Unavailable".to_string()
    } else {
        extra.clip.items.first().map_or("Empty".to_string(), |e| e.lines().0)
    };
    tile(p, r, b, PAD + tw + 10.0, y, tw, I_CLIP, "Clipboard", &clip_sub, false, extra.clip_available, PanelHit::ClipOpen, PanelHit::ClipOpen);
    y += 58.0 + 10.0;
    // Display (chế độ, tỉ lệ của màn hình; chữ dài nên gần hết bề rộng) và nút vuông Accent color
    // (vòng tròn tô màu nhấn đang dùng).
    let display_sub = crate::model::display::summary(extra.outputs);
    let dw = WIDTH - 2.0 * PAD - 10.0 - TILE_H;
    tile(p, r, b, PAD, y, dw, lucide::MONITOR, "Display", &display_sub, false, true, PanelHit::DisplayOpen, PanelHit::DisplayOpen);
    accent_button(p, r, WIDTH - PAD - TILE_H, y);
    y += TILE_H + 12.0;

    // Thanh trượt.
    if let Some(a) = sys.audio {
        volume_slider(p, r, y, a);
        y += 34.0;
    }
    if let Some(level) = sys.brightness {
        brightness_slider(p, r, y, level);
        y += 34.0;
    }
    if let Some(bat) = sys.battery {
        let cy = y + 11.0;
        let icon_w = p.measure(r, battery_icon(bat.percent), 14.0);
        let base = p.mid(r, 14.0, cy);
        let color = if bat.percent <= 15 && !bat.charging { RED } else { MUTED };
        p.text(r, battery_icon(bat.percent), 14.0, PAD + 2.0, base, color);
        let mut x = PAD + 2.0 + icon_w + 10.0;
        if bat.charging {
            let base = p.mid(r, 12.0, cy);
            x += p.text(r, I_BOLT, 13.0, x, base, accent()) + 6.0;
        }
        let text = if bat.full {
            "Fully charged".to_string()
        } else if bat.charging {
            format!("{}% · Charging", bat.percent)
        } else {
            format!("{}% remaining", bat.percent)
        };
        let base = p.mid(r, 12.0, cy);
        p.text(r, &text, 12.0, x, base, MUTED);
        y += 26.0;
    }

    if let Some(pl) = player {
        y += 6.0;
        media_card(p, r, b, y, pl);
        y += MEDIA_H + 6.0;
    }

    if !tray.is_empty() {
        p.separator(y + 4.0);
        y += 14.0;
        y = tray_section(p, r, y, tray);
    }

    p.separator(y + 4.0);
    y += 16.0;
    y = calendar(p, r, b, y, ui, today);
    p.separator(y + 4.0);
    y += 18.0;

    // Hàng nút nguồn.
    let n = Power::ALL.len() as f32;
    let d = 40.0;
    let gap = (WIDTH - 2.0 * PAD - n * d) / (n - 1.0);
    for (i, pw) in Power::ALL.iter().enumerate() {
        let x = PAD + i as f32 * (d + gap);
        let confirm = ui.confirm == Some(*pw);
        let bg = if confirm {
            RED
        } else if p.hovered(PanelHit::Power(*pw)) {
            HOVER
        } else {
            TILE
        };
        p.round_rect(x, y, d, d, d / 2.0, bg);
        p.centered(r, pw.icon(), 15.0, x + d / 2.0, y + d / 2.0, if confirm { FG } else { MUTED });
        p.region(x, y, d, d, PanelHit::Power(*pw));
    }
    y += d;
    if let Some(pw) = ui.confirm {
        p.centered(r, pw.confirm_text(), 11.0, WIDTH / 2.0, y + 14.0, RED);
        y += 22.0;
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tile(
    p: &mut PanelPainter,
    r: &mut Renderer,
    b: &mut Renderer,
    x: f32,
    y: f32,
    w: f32,
    icon: &str,
    title: &str,
    sub: &str,
    on: bool,
    available: bool,
    toggle: PanelHit,
    open: PanelHit,
) {
    let h = 58.0;
    let bg = if available && (p.hovered(open) || p.hovered(toggle)) { HOVER } else { TILE };
    p.round_rect(x, y, w, h, 12.0, bg);
    let d = 34.0;
    let (cx, cy) = (x + 12.0 + d / 2.0, y + h / 2.0);
    let circle = if on { accent() } else if p.hovered(toggle) { CONTROL } else { TRACK };
    p.round_rect(cx - d / 2.0, cy - d / 2.0, d, d, d / 2.0, circle);
    let icon_color = match (on, available) {
        (true, _) => on_accent(),
        (false, true) => FG,
        (false, false) => DIM,
    };
    p.centered(r, icon, 16.0, cx, cy, icon_color);
    let tx = x + 12.0 + d + 10.0;
    let max = w - (tx - x) - 20.0;
    let base = p.mid(b, 13.0, y + 22.0);
    let t = p.fit(b, title, 13.0, max);
    p.text(b, &t, 13.0, tx, base, if available { FG } else { DIM });
    let base = p.mid(r, 11.0, y + 39.0);
    let s = p.fit(r, sub, 11.0, max);
    p.text(r, &s, 11.0, tx, base, MUTED);
    if available {
        p.centered(r, I_RIGHT, 12.0, x + w - 14.0, cy, DIM);
        p.region(x + 6.0, y + 6.0, d + 12.0, h - 12.0, toggle);
        p.region(x, y, w, h, open);
    }
}

/// Chiều cao một ô (Wi-Fi, Display…).
const TILE_H: f32 = 58.0;

/// Nút vuông mở trang Accent color: vòng tròn tô màu nhấn đang dùng, biểu tượng bảng màu.
fn accent_button(p: &mut PanelPainter, r: &mut Renderer, x: f32, y: f32) {
    let hit = PanelHit::AccentOpen;
    let bg = if p.hovered(hit) { HOVER } else { TILE };
    p.round_rect(x, y, TILE_H, TILE_H, 12.0, bg);
    let d = 34.0;
    let c = x + TILE_H / 2.0;
    p.round_rect(c - d / 2.0, y + (TILE_H - d) / 2.0, d, d, d / 2.0, accent());
    p.centered(r, lucide::PALETTE, 16.0, c, y + TILE_H / 2.0, on_accent());
    p.region(x, y, TILE_H, TILE_H, hit);
}

/// Ô "đang phát": ảnh bìa, tên bài, "ca sĩ · app", nút bài trước / phát-dừng / bài sau.
pub(super) fn media_card(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, pl: &Player) {
    let (x, w) = (PAD, WIDTH - 2.0 * PAD);
    p.round_rect(x, y, w, MEDIA_H, 12.0, TILE);
    let art = 44.0;
    let (ax, ay) = (x + 10.0, y + (MEDIA_H - art) / 2.0);
    match &pl.art {
        Some(icon) => p.image(icon, ax, ay, art, 8.0, TILE),
        None => {
            p.round_rect(ax, ay, art, art, 8.0, TRACK);
            p.centered(r, I_MUSIC, 18.0, ax + art / 2.0, ay + art / 2.0, MUTED);
        }
    }
    // Nút, từ phải sang trái.
    let d = 30.0;
    let cy = y + MEDIA_H / 2.0;
    let next_x = x + w - 10.0 - d;
    let play_x = next_x - d - 4.0;
    let prev_x = play_x - d - 4.0;
    let playing = pl.status == Playback::Playing;
    let can_toggle = if playing { pl.can_pause } else { pl.can_play };
    let button = |p: &mut PanelPainter, r: &mut Renderer, bx: f32, icon: &str, enabled: bool, main: bool, hit: PanelHit| {
        let hover = enabled && p.hovered(hit);
        let (bg, fg) = match (main, enabled) {
            (true, true) => (Some(accent()), on_accent()),
            (true, false) => (Some(TRACK), DIM),
            (false, true) => (hover.then_some(HOVER), FG),
            (false, false) => (None, DIM),
        };
        if let Some(bg) = bg {
            p.round_rect(bx, cy - d / 2.0, d, d, d / 2.0, bg);
        }
        p.centered(r, icon, if main { 15.0 } else { 16.0 }, bx + d / 2.0, cy, fg);
        if enabled {
            p.region(bx, cy - d / 2.0, d, d, hit);
        }
    };
    button(p, r, prev_x, I_PREV, pl.can_prev, false, PanelHit::MediaPrev);
    button(p, r, play_x, if playing { I_PAUSE } else { I_PLAY }, can_toggle, true, PanelHit::MediaPlayPause);
    button(p, r, next_x, I_NEXT, pl.can_next, false, PanelHit::MediaNext);
    // Tên bài và "ca sĩ · app".
    let tx = ax + art + 12.0;
    let max = prev_x - 8.0 - tx;
    let name = pl.display_name();
    let (title, sub) = if pl.title.is_empty() {
        (name, pl.artist.clone())
    } else {
        let sub = [pl.artist.as_str(), name.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        (pl.title.clone(), sub)
    };
    let title = p.fit(b, &title, 13.0, max);
    let base = p.mid(b, 13.0, if sub.is_empty() { cy } else { cy - 9.0 });
    p.text(b, &title, 13.0, tx, base, FG);
    if !sub.is_empty() {
        let sub = p.fit(r, &sub, 12.0, max);
        let base = p.mid(r, 12.0, cy + 10.0);
        p.text(r, &sub, 12.0, tx, base, MUTED);
    }
}

/// Thanh âm lượng ở hàng `y`; vẽ lại riêng được ([`Component::Volume`]).
pub(super) fn volume_slider(p: &mut PanelPainter, r: &mut Renderer, y: f32, a: Audio) {
    slider(p, r, y, volume_icon(a.volume, a.muted), a.volume.min(1.0), a.muted, Some(PanelHit::Mute), PanelHit::Volume);
    p.component(Component::Volume, y);
}

/// Thanh độ sáng ở hàng `y`; vẽ lại riêng được ([`Component::Brightness`]).
pub(super) fn brightness_slider(p: &mut PanelPainter, r: &mut Renderer, y: f32, level: f32) {
    slider(p, r, y, I_SUN, level, false, None, PanelHit::Brightness);
    p.component(Component::Brightness, y);
}

pub(super) fn slider(p: &mut PanelPainter, r: &mut Renderer, y: f32, icon: &str, value: f32, muted: bool, icon_hit: Option<PanelHit>, hit: PanelHit) {
    let label = format!("{}%", (value * 100.0).round() as i32);
    slider_labeled(p, r, y, icon, value, muted, icon_hit, hit, &label);
}

/// Thanh trượt kèm chữ `label` bên phải (giá trị đang chọn).
#[allow(clippy::too_many_arguments)]
pub(super) fn slider_labeled(p: &mut PanelPainter, r: &mut Renderer, y: f32, icon: &str, value: f32, muted: bool, icon_hit: Option<PanelHit>, hit: PanelHit, label: &str) {
    let cy = y + 16.0;
    let icon_color = if icon_hit.is_some_and(|h| p.hovered(h)) { FG } else { MUTED };
    p.centered(r, icon, 16.0, PAD + 10.0, cy, icon_color);
    if let Some(h) = icon_hit {
        p.region(PAD - 4.0, y, 30.0, 32.0, h);
    }
    let (x0, x1) = (PAD + 34.0, WIDTH - PAD - 46.0);
    let len = x1 - x0;
    p.round_rect(x0, cy - 3.0, len, 6.0, 3.0, TRACK);
    let fill = if muted { DIM } else { accent() };
    let v = value.clamp(0.0, 1.0);
    if v > 0.0 {
        p.round_rect(x0, cy - 3.0, (len * v).max(6.0), 6.0, 3.0, fill);
    }
    let knob = if p.hovered(hit) { 18.0 } else { 16.0 };
    p.round_rect(x0 + len * v - knob / 2.0, cy - knob / 2.0, knob, knob, knob / 2.0, FG);
    p.right(r, label, 12.0, WIDTH - PAD, cy, MUTED);
    p.region(x0 - SLIDER_INSET, y, len + 2.0 * SLIDER_INSET, 32.0, hit);
}

pub(super) fn calendar(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, ui: &Ui, today: NaiveDate) -> f32 {
    let (year, month) = shifted_month(today, ui.month);
    let title = format!("{} {year}", platform::time::MONTHS[month as usize - 1]);
    let tw = p.measure(b, &title, 13.0);
    let title_color = if p.hovered(PanelHit::MonthToday) { accent() } else { FG };
    let base = p.mid(b, 13.0, y + 14.0);
    p.text(b, &title, 13.0, PAD + 2.0, base, title_color);
    if ui.month != 0 {
        p.region(PAD, y, tw + 8.0, 28.0, PanelHit::MonthToday);
    }
    for (hit, icon, x) in [(PanelHit::MonthPrev, I_LEFT, WIDTH - PAD - 62.0), (PanelHit::MonthNext, I_RIGHT, WIDTH - PAD - 28.0)] {
        if p.hovered(hit) {
            p.round_rect(x, y, 28.0, 28.0, 14.0, HOVER);
        }
        p.centered(r, icon, 14.0, x + 14.0, y + 14.0, MUTED);
        p.region(x, y, 28.0, 28.0, hit);
    }
    let y = y + 34.0;
    let cw = (WIDTH - 2.0 * PAD) / 7.0;
    for (i, name) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        p.centered(r, name, 11.0, PAD + cw * (i as f32 + 0.5), y + 9.0, DIM);
    }
    let y = y + 24.0;
    let ch = 30.0;
    for (i, (date, inside)) in month_grid(year, month).iter().enumerate() {
        let (row, col) = (i / 7, i % 7);
        let cx = PAD + cw * (col as f32 + 0.5);
        let cy = y + ch * (row as f32 + 0.5);
        let is_today = *date == today;
        if is_today {
            p.round_rect(cx - 13.0, cy - 13.0, 26.0, 26.0, 13.0, accent());
        }
        let color = match (is_today, *inside) {
            (true, _) => on_accent(),
            (false, true) => FG,
            (false, false) => DIM,
        };
        p.centered(r, &date.day().to_string(), 12.0, cx, cy, color);
    }
    y + ch * 6.0
}

/// Mục "Background apps": lưới hai cột, mỗi ô một app (biểu tượng + tên).
pub(super) fn tray_section(p: &mut PanelPainter, r: &mut Renderer, y: f32, tray: &[TrayItem]) -> f32 {
    let base = p.mid(r, 11.0, y + 8.0);
    p.text(r, "Background apps", 11.0, PAD + 2.0, base, DIM);
    let mut y = y + 22.0;
    let cw = (WIDTH - 2.0 * PAD - 8.0) / 2.0;
    let ch = 36.0;
    for (i, item) in tray.iter().enumerate() {
        let (col, row) = (i % 2, i / 2);
        let x = PAD + col as f32 * (cw + 8.0);
        let cy = y + row as f32 * (ch + 8.0);
        let hit = PanelHit::TrayItem(i);
        let bg = if p.hovered(hit) { HOVER } else { TILE };
        p.round_rect(x, cy, cw, ch, 10.0, bg);
        if let Some(icon) = &item.icon {
            p.icon(icon, x + 10.0, cy + 9.0, 18.0);
        }
        let name = p.fit(r, item.name(), 12.0, cw - 44.0 - 10.0);
        let base = p.mid(r, 12.0, cy + ch / 2.0);
        p.text(r, &name, 12.0, x + 36.0, base, if item.status == Status::Passive { MUTED } else { FG });
        if item.status == Status::NeedsAttention {
            p.round_rect(x + cw - 14.0, cy + ch / 2.0 - 3.0, 6.0, 6.0, 3.0, accent());
        }
        p.region(x, cy, cw, ch, hit);
    }
    y += tray.len().div_ceil(2) as f32 * (ch + 8.0) - 8.0;
    y + 6.0
}
