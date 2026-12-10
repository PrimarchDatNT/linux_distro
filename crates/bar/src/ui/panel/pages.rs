//! Các trang con của trung tâm điều khiển: Wi-Fi (mạng, ô mật khẩu), Bluetooth (thiết bị), Night
//! Light (nhiệt độ màu, lịch), menu của một app trong khay.


use textrender::Renderer;
use ui_kit::palette::{accent, CONTROL, DIM, FG, FIELD, HOVER, LINE, MUTED, on_accent, TILE};

use crate::model::system::{BtDevice, Network, System};
use crate::model::tray::{MenuItem, Toggle, TrayItem};
use crate::ui::glyphs::{
    I_BT, I_LOCK, I_NIGHT, I_SEARCH, I_WIFI, wifi_icon, wifi_partial,
};


use super::*;

/// Nút quay lại và tên trang; trả về chỗ bắt đầu nội dung.
pub(super) fn back_title(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, title: &str) -> f32 {
    let y = PAD - 2.0;
    if p.hovered(PanelHit::Back) {
        p.round_rect(PAD - 4.0, y, 32.0, 32.0, 16.0, HOVER);
    }
    p.centered(r, I_LEFT, 15.0, PAD + 12.0, y + 16.0, FG);
    p.region(PAD - 4.0, y, 32.0, 32.0, PanelHit::Back);
    let base = p.mid(b, 14.0, y + 16.0);
    p.text(b, title, 14.0, PAD + 34.0, base, FG);
    y + 32.0 + 10.0
}

/// Đầu trang con: nút quay lại, tên trang, công tắc, nút tìm (`scan`: biểu tượng, đang tìm) khi bật.
pub(super) fn header(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, title: &str, on: bool, scan: Option<(&str, bool)>) -> f32 {
    let y = PAD - 2.0;
    back_title(p, r, b, title);
    // Công tắc.
    let (sw, sh) = (40.0, 22.0);
    let sx = WIDTH - PAD - sw;
    let sy = y + 16.0 - sh / 2.0;
    p.round_rect(sx, sy, sw, sh, sh / 2.0, if on { accent() } else { CONTROL });
    let kx = if on { sx + sw - sh + 3.0 } else { sx + 3.0 };
    p.round_rect(kx, sy + 3.0, sh - 6.0, sh - 6.0, (sh - 6.0) / 2.0, FG);
    p.region(sx - 4.0, y, sw + 8.0, 32.0, PanelHit::Switch);
    if let (true, Some((scan_icon, scanning))) = (on, scan) {
        let bx = sx - 40.0;
        if p.hovered(PanelHit::Scan) {
            p.round_rect(bx, y, 32.0, 32.0, 16.0, HOVER);
        }
        p.centered(r, scan_icon, 13.0, bx + 16.0, y + 16.0, if scanning { accent() } else { MUTED });
        p.region(bx, y, 32.0, 32.0, PanelHit::Scan);
    }
    y + 32.0 + 10.0
}

/// Trang menu của một app trong khay.
pub(super) fn tray_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, tray: &[TrayItem], menu: Option<&[MenuItem]>, ui: &Ui) -> f32 {
    let item = ui.tray_key.as_ref().and_then(|k| tray.iter().find(|t| t.key == *k));
    let title = item.map_or("App", |t| t.name());
    // Đầu trang: nút quay lại, biểu tượng và tên app.
    let y = PAD - 2.0;
    if p.hovered(PanelHit::Back) {
        p.round_rect(PAD - 4.0, y, 32.0, 32.0, 16.0, HOVER);
    }
    p.centered(r, I_LEFT, 15.0, PAD + 12.0, y + 16.0, FG);
    p.region(PAD - 4.0, y, 32.0, 32.0, PanelHit::Back);
    let mut tx = PAD + 34.0;
    if let Some(icon) = item.and_then(|t| t.icon.as_ref()) {
        p.icon(icon, tx, y + 6.0, 20.0);
        tx += 28.0;
    }
    let name = p.fit(b, title, 14.0, WIDTH - PAD - tx);
    let base = p.mid(b, 14.0, y + 16.0);
    p.text(b, &name, 14.0, tx, base, FG);
    let mut y = y + 42.0;

    let Some(menu) = menu else {
        p.centered(r, "Loading menu…", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    };
    let items: Vec<&MenuItem> = submenu(menu, &ui.menu_path).iter().filter(|m| m.visible).collect();
    if items.iter().all(|m| m.separator) {
        p.centered(r, "This app has no menu", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    }
    for m in items {
        if m.separator {
            p.separator(y + 4.0);
            y += 9.0;
            continue;
        }
        let h = 34.0;
        let hit = PanelHit::MenuItem(m.id);
        if m.enabled && p.hovered(hit) {
            p.round_rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, 8.0, TILE);
        }
        let cy = y + h / 2.0;
        let color = if m.enabled { FG } else { DIM };
        match m.toggle {
            Toggle::Check(true) => p.centered(r, I_CHECK, 13.0, PAD + 8.0, cy, accent()),
            Toggle::Radio(on) => p.centered(r, if on { lucide::CIRCLE_DOT } else { lucide::CIRCLE }, 13.0, PAD + 8.0, cy, if on { accent() } else { DIM }),
            _ => {}
        }
        let has_children = !m.children.is_empty();
        let label = p.fit(r, &m.label, 13.0, WIDTH - 2.0 * PAD - 28.0 - if has_children { 20.0 } else { 0.0 });
        let base = p.mid(r, 13.0, cy);
        p.text(r, &label, 13.0, PAD + 24.0, base, color);
        if has_children {
            p.centered(r, I_RIGHT, 12.0, WIDTH - PAD - 8.0, cy, DIM);
        }
        if m.enabled {
            p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
        }
        y += h;
    }
    y + PAD
}

pub(super) fn wifi_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, sys: &System, ui: &Ui) -> f32 {
    let Some(wifi) = &sys.wifi else {
        let mut y = header(p, r, b, "Wi-Fi", false, Some((I_REFRESH, false)));
        p.centered(r, "No Wi-Fi adapter (or NetworkManager is missing)", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Wi-Fi", wifi.enabled, Some((I_REFRESH, false)));
    if !wifi.enabled {
        p.centered(r, "Wi-Fi is off", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else if wifi.networks.is_empty() {
        p.centered(r, "No networks found", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else {
        for (i, net) in wifi.networks.iter().take(10).enumerate() {
            y = network_row(p, r, b, y, i, net, ui);
        }
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

pub(super) fn network_row(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, net: &Network, ui: &Ui) -> f32 {
    let h = 40.0;
    let hit = PanelHit::Network(i);
    let asking = ui.password.as_ref().is_some_and(|(ssid, _)| *ssid == net.ssid);
    if p.hovered(hit) || asking {
        p.round_rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, if asking { h + 46.0 } else { h }, 10.0, TILE);
    }
    let cy = y + h / 2.0;
    let icon = wifi_icon(net.signal);
    if wifi_partial(icon) {
        p.centered(r, I_WIFI, 15.0, PAD + 10.0, cy, CONTROL);
    }
    p.centered(r, icon, 15.0, PAD + 10.0, cy, if net.active { accent() } else { FG });
    let mut right = WIDTH - PAD - 2.0;
    if net.active {
        let w = p.measure(r, I_CHECK, 14.0);
        p.right(r, I_CHECK, 14.0, right, cy, accent());
        right -= w + 10.0;
    }
    if net.secure {
        let w = p.measure(r, I_LOCK, 13.0);
        p.right(r, I_LOCK, 13.0, right, cy, DIM);
        right -= w + 10.0;
    }
    let font: &mut Renderer = if net.active { &mut *b } else { &mut *r };
    let name = p.fit(font, &net.ssid, 13.0, right - (PAD + 30.0));
    let base = p.mid(font, 13.0, cy);
    p.text(font, &name, 13.0, PAD + 30.0, base, FG);
    p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
    let mut y = y + h;
    if let Some((_, typed)) = ui.password.as_ref().filter(|_| asking) {
        // Ô mật khẩu (chỉ hiện chấm) với nút Kết nối, Huỷ.
        let fx = PAD + 4.0;
        let bw = 64.0;
        let fw = WIDTH - 2.0 * PAD - 8.0 - 2.0 * (bw + 6.0);
        p.round_rect(fx, y, fw, 34.0, 8.0, FIELD);
        if *typed == 0 {
            let base = p.mid(r, 12.0, y + 17.0);
            p.text(r, "Password", 12.0, fx + 10.0, base, DIM);
        } else {
            let n = (*typed).min(((fw - 30.0) / 11.0) as usize);
            for j in 0..n {
                p.round_rect(fx + 12.0 + j as f32 * 11.0, y + 13.0, 7.0, 7.0, 3.5, FG);
            }
        }
        // Con trỏ nhập.
        let caret_x = fx + 12.0 + (*typed).min(((fw - 30.0) / 11.0) as usize) as f32 * 11.0;
        p.round_rect(caret_x, y + 8.0, 1.5, 18.0, 0.0, accent());
        let bx = fx + fw + 6.0;
        for (hit, label, bg, fg, x) in [
            (PanelHit::PasswordConnect, "Connect", accent(), on_accent(), bx),
            (PanelHit::PasswordCancel, "Cancel", if p.hovered(PanelHit::PasswordCancel) { HOVER } else { LINE }, FG, bx + bw + 6.0),
        ] {
            p.round_rect(x, y, bw, 34.0, 8.0, bg);
            p.centered(b, label, 12.0, x + bw / 2.0, y + 17.0, fg);
            p.region(x, y, bw, 34.0, hit);
        }
        y += 46.0;
    }
    y
}

pub(super) fn bt_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, sys: &System, ui: &Ui) -> f32 {
    let _ = ui;
    let Some(bt) = &sys.bluetooth else {
        let mut y = header(p, r, b, "Bluetooth", false, Some((I_SEARCH, false)));
        p.centered(r, "No Bluetooth adapter", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Bluetooth", bt.powered, Some((I_SEARCH, bt.scanning)));
    if !bt.powered {
        p.centered(r, "Bluetooth is off", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
    } else {
        let paired: Vec<(usize, &BtDevice)> = bt.devices.iter().enumerate().filter(|(_, d)| d.paired).collect();
        let fresh: Vec<(usize, &BtDevice)> = bt.devices.iter().enumerate().filter(|(_, d)| !d.paired).collect();
        if paired.is_empty() && fresh.is_empty() {
            let text = if bt.scanning { "Searching for devices…" } else { "No devices yet. Click the magnifier to search." };
            p.centered(r, text, 12.0, WIDTH / 2.0, y + 20.0, MUTED);
            y += 44.0;
        }
        for (title, list) in [("My devices", paired), ("New devices", fresh)] {
            if list.is_empty() {
                continue;
            }
            let base = p.mid(r, 11.0, y + 10.0);
            p.text(r, title, 11.0, PAD + 2.0, base, DIM);
            y += 22.0;
            for (i, d) in list {
                y = device_row(p, r, b, y, i, d);
            }
            y += 4.0;
        }
        if bt.scanning && !bt.devices.iter().all(|d| d.paired) {
            p.centered(r, "Searching for devices…", 11.0, WIDTH / 2.0, y + 10.0, MUTED);
            y += 22.0;
        }
    }
    status_line(p, r, sys, &mut y);
    y + PAD
}

/// Trang Night Light: công tắc, trạng thái lúc này, thanh trượt nhiệt độ màu ban đêm, lịch.
/// Dòng trạng thái của trang Night Light ở hàng `y`; vẽ lại riêng được ([`Component::NightStatus`]).
pub(super) fn night_status_line(p: &mut PanelPainter, r: &mut Renderer, y: f32, night: &ipc::NightLight) {
    let status = night_status(night);
    p.text_mid(r, &status, 12.0, PAD + 2.0, y + 8.0, if night.active { accent() } else { MUTED });
    p.component(Component::NightStatus, y);
}

/// Thanh nhiệt độ màu Night Light ở hàng `y`; vẽ lại riêng được ([`Component::NightTemp`]).
pub(super) fn night_slider(p: &mut PanelPainter, r: &mut Renderer, y: f32, night: &ipc::NightLight) {
    let span = (NIGHT_MAX - NIGHT_MIN) as f32;
    let value = (night.temperature.clamp(NIGHT_MIN, NIGHT_MAX) - NIGHT_MIN) as f32 / span;
    let label = format!("{}K", night.temperature);
    super::main_page::slider_labeled(p, r, y, I_NIGHT, value, !night.enabled, None, PanelHit::NightTemp, &label);
    p.component(Component::NightTemp, y);
}

pub(super) fn night_page(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, night: &ipc::NightLight) -> f32 {
    let mut y = header(p, r, b, "Night Light", night.enabled && night.available, None);
    if !night.available {
        p.centered(r, "Only available in a real session (not nested)", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        return y + 44.0 + PAD;
    }
    night_status_line(p, r, y, night);
    y += 24.0;
    night_slider(p, r, y, night);
    y += 32.0;
    p.text_mid(r, "Warm", 10.0, PAD + 34.0, y + 4.0, DIM);
    p.right(r, "Cool", 10.0, WIDTH - PAD - 46.0, y + 4.0, DIM);
    y += 20.0;
    let schedule = match (&night.schedule, night.sun) {
        (None, _) => "Schedule: always on".to_string(),
        (Some((from, until)), true) => format!("Schedule: sunset to sunrise ({from} – {until})"),
        (Some((from, until)), false) => format!("Schedule: {from} – {until}"),
    };
    let schedule = p.fit(r, &schedule, 12.0, WIDTH - 2.0 * PAD);
    p.text_mid(r, &schedule, 12.0, PAD + 2.0, y + 8.0, FG);
    y += 22.0;
    let hint = p.fit(r, "Set the schedule in KDE System Settings, Night Light", 11.0, WIDTH - 2.0 * PAD);
    p.text_mid(r, &hint, 11.0, PAD + 2.0, y + 8.0, DIM);
    y + 18.0 + PAD
}

/// Nhiệt độ màu ban đêm chọn được trên thanh trượt (như KDE).
pub const NIGHT_MIN: u32 = 1000;
pub const NIGHT_MAX: u32 = 6500;

/// Dòng trạng thái của Night Light (cũng là chữ nhỏ trên ô ở trang chính).
pub(super) fn night_status(night: &ipc::NightLight) -> String {
    match (&night.schedule, night.active) {
        _ if !night.available => "Unavailable".into(),
        _ if !night.enabled => "Off".into(),
        (None, _) => format!("On · {}K", night.temperature),
        (Some((_, until)), true) => format!("On until {until}"),
        (Some((from, _)), false) => format!("Starts at {from}"),
    }
}

pub(super) fn device_row(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, d: &BtDevice) -> f32 {
    let h = 40.0;
    let hit = PanelHit::Device(i);
    if p.hovered(hit) {
        p.round_rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, 10.0, TILE);
    }
    let cy = y + h / 2.0;
    p.centered(r, device_icon(d), 15.0, PAD + 10.0, cy, if d.connected { accent() } else { FG });
    let state = match (d.paired, d.connected) {
        (_, true) => ("Connected", accent()),
        (true, false) => ("Not connected", DIM),
        (false, false) => ("Pair", MUTED),
    };
    let sw = p.measure(r, state.0, 11.0);
    p.right(r, state.0, 11.0, WIDTH - PAD - 2.0, cy, state.1);
    let font: &mut Renderer = if d.connected { &mut *b } else { &mut *r };
    let name = p.fit(font, &d.name, 13.0, WIDTH - PAD - 2.0 - sw - 12.0 - (PAD + 30.0));
    let base = p.mid(font, 13.0, cy);
    p.text(font, &name, 13.0, PAD + 30.0, base, FG);
    p.region(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, hit);
    y + h
}

pub(super) fn device_icon(d: &BtDevice) -> &'static str {
    let i = d.icon.as_str();
    if i.starts_with("audio") {
        lucide::HEADPHONES
    } else if i == "input-keyboard" {
        lucide::KEYBOARD
    } else if i.starts_with("input-mouse") || i == "input-tablet" {
        lucide::MOUSE
    } else if i == "input-gaming" {
        lucide::GAMEPAD_2
    } else if i == "phone" {
        lucide::SMARTPHONE
    } else if i == "computer" {
        lucide::LAPTOP
    } else {
        I_BT
    }
}
