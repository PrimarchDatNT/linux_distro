//! Các trang con của trung tâm điều khiển: Wi-Fi (mạng, ô mật khẩu), Bluetooth (thiết bị), menu của
//! một app trong khay.


use textrender::Renderer;
use ui_kit::palette::{ACCENT, CONTROL, DIM, FG, FIELD, HOVER, LINE, MUTED, ON_ACCENT, TILE};

use crate::model::system::{BtDevice, Network, System};
use crate::model::tray::{MenuItem, Toggle, TrayItem};
use crate::ui::glyphs::{
    I_BT, I_LOCK, I_SEARCH, wifi_icon,
};


use super::*;

/// Đầu trang con: nút quay lại, tên trang, nút tìm, công tắc.
pub(super) fn header(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, title: &str, on: bool, scan_icon: &str, scanning: bool) -> f32 {
    let y = PAD - 2.0;
    if p.hovered(PanelHit::Back) {
        p.round_rect(PAD - 4.0, y, 32.0, 32.0, 16.0, HOVER);
    }
    p.centered(r, I_LEFT, 12.0, PAD + 12.0, y + 16.0, FG);
    p.region(PAD - 4.0, y, 32.0, 32.0, PanelHit::Back);
    let base = p.mid(b, 14.0, y + 16.0);
    p.text(b, title, 14.0, PAD + 34.0, base, FG);
    // Công tắc.
    let (sw, sh) = (40.0, 22.0);
    let sx = WIDTH - PAD - sw;
    let sy = y + 16.0 - sh / 2.0;
    p.round_rect(sx, sy, sw, sh, sh / 2.0, if on { ACCENT } else { CONTROL });
    let kx = if on { sx + sw - sh + 3.0 } else { sx + 3.0 };
    p.round_rect(kx, sy + 3.0, sh - 6.0, sh - 6.0, (sh - 6.0) / 2.0, FG);
    p.region(sx - 4.0, y, sw + 8.0, 32.0, PanelHit::Switch);
    if on {
        let bx = sx - 40.0;
        if p.hovered(PanelHit::Scan) {
            p.round_rect(bx, y, 32.0, 32.0, 16.0, HOVER);
        }
        p.centered(r, scan_icon, 13.0, bx + 16.0, y + 16.0, if scanning { ACCENT } else { MUTED });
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
    p.centered(r, I_LEFT, 12.0, PAD + 12.0, y + 16.0, FG);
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
            Toggle::Check(true) => p.centered(r, I_CHECK, 11.0, PAD + 8.0, cy, ACCENT),
            Toggle::Radio(on) => p.centered(r, if on { "\u{f192}" } else { "\u{f10c}" }, 11.0, PAD + 8.0, cy, if on { ACCENT } else { DIM }),
            _ => {}
        }
        let has_children = !m.children.is_empty();
        let label = p.fit(r, &m.label, 13.0, WIDTH - 2.0 * PAD - 28.0 - if has_children { 20.0 } else { 0.0 });
        let base = p.mid(r, 13.0, cy);
        p.text(r, &label, 13.0, PAD + 24.0, base, color);
        if has_children {
            p.centered(r, I_RIGHT, 9.0, WIDTH - PAD - 8.0, cy, DIM);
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
        let mut y = header(p, r, b, "Wi-Fi", false, I_REFRESH, false);
        p.centered(r, "No Wi-Fi adapter (or NetworkManager is missing)", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Wi-Fi", wifi.enabled, I_REFRESH, false);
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
    p.centered(r, wifi_icon(net.signal), 15.0, PAD + 10.0, cy, if net.active { ACCENT } else { FG });
    let mut right = WIDTH - PAD - 2.0;
    if net.active {
        let w = p.measure(r, I_CHECK, 12.0);
        p.right(r, I_CHECK, 12.0, right, cy, ACCENT);
        right -= w + 10.0;
    }
    if net.secure {
        let w = p.measure(r, I_LOCK, 11.0);
        p.right(r, I_LOCK, 11.0, right, cy, DIM);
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
        p.round_rect(caret_x, y + 8.0, 1.5, 18.0, 0.0, ACCENT);
        let bx = fx + fw + 6.0;
        for (hit, label, bg, fg, x) in [
            (PanelHit::PasswordConnect, "Connect", ACCENT, ON_ACCENT, bx),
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
        let mut y = header(p, r, b, "Bluetooth", false, I_SEARCH, false);
        p.centered(r, "No Bluetooth adapter", 12.0, WIDTH / 2.0, y + 20.0, MUTED);
        y += 44.0;
        return y + PAD;
    };
    let mut y = header(p, r, b, "Bluetooth", bt.powered, I_SEARCH, bt.scanning);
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

pub(super) fn device_row(p: &mut PanelPainter, r: &mut Renderer, b: &mut Renderer, y: f32, i: usize, d: &BtDevice) -> f32 {
    let h = 40.0;
    let hit = PanelHit::Device(i);
    if p.hovered(hit) {
        p.round_rect(PAD - 6.0, y, WIDTH - 2.0 * PAD + 12.0, h, 10.0, TILE);
    }
    let cy = y + h / 2.0;
    p.centered(r, device_icon(d), 15.0, PAD + 10.0, cy, if d.connected { ACCENT } else { FG });
    let state = match (d.paired, d.connected) {
        (_, true) => ("Connected", ACCENT),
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
        "\u{f025}"
    } else if i == "input-keyboard" {
        "\u{f11c}"
    } else if i.starts_with("input-mouse") || i == "input-tablet" {
        "\u{f245}"
    } else if i == "input-gaming" {
        "\u{f11b}"
    } else if i == "phone" {
        "\u{f10b}"
    } else if i == "computer" {
        "\u{f109}"
    } else {
        I_BT
    }
}
