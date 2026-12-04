//! Trang Accent color: màu nhấn của theme (desktop đang xem, công tắc đang bật, viền cửa sổ đang
//! chọn…). Bảng màu chọn sẵn, hoặc tự gõ mã màu. Chọn xong compositor ghi vào cấu hình và báo mọi
//! phần của TRE.

use textrender::Renderer;
use ui_kit::palette::{
    self, ACCENT_PRESETS, DIM, FG, FIELD, HOVER, LINE, MUTED, SURFACE, accent, on_accent, on_color,
};

use super::pages::back_title;
use super::*;

/// Số ô màu mỗi hàng, cỡ ô.
const COLS: usize = 5;
const SWATCH: f32 = 40.0;
const ROW: f32 = 54.0;
/// Ô nhập mã màu.
const FIELD_H: f32 = 36.0;
const APPLY_W: f32 = 72.0;

pub(super) fn accent_page(
    p: &mut PanelPainter,
    r: &mut Renderer,
    b: &mut Renderer,
    ui: &Ui,
) -> f32 {
    let mut y = back_title(p, r, b, "Accent color");
    let current = accent();
    let gap = (WIDTH - 2.0 * PAD - COLS as f32 * SWATCH) / (COLS as f32 - 1.0);
    for (i, (_, c)) in ACCENT_PRESETS.iter().enumerate() {
        let (col, row) = (i % COLS, i / COLS);
        let x = PAD + col as f32 * (SWATCH + gap);
        let sy = y + 4.0 + row as f32 * ROW;
        let hit = PanelHit::AccentPreset(i);
        let selected = *c == current;
        if selected || p.hovered(hit) {
            // Vòng ngoài: sáng khi đang chọn, xám khi rê chuột.
            let ring = if selected { FG } else { HOVER };
            p.round_rect(
                x - 4.0,
                sy - 4.0,
                SWATCH + 8.0,
                SWATCH + 8.0,
                SWATCH / 2.0 + 4.0,
                ring,
            );
            p.round_rect(
                x - 2.0,
                sy - 2.0,
                SWATCH + 4.0,
                SWATCH + 4.0,
                SWATCH / 2.0 + 2.0,
                SURFACE,
            );
        }
        p.round_rect(x, sy, SWATCH, SWATCH, SWATCH / 2.0, *c);
        if selected {
            p.centered(
                r,
                I_CHECK,
                16.0,
                x + SWATCH / 2.0,
                sy + SWATCH / 2.0,
                on_color(*c),
            );
        }
        p.region(x - 4.0, sy - 4.0, SWATCH + 8.0, SWATCH + 8.0, hit);
    }
    let rows = ACCENT_PRESETS.len().div_ceil(COLS) as f32;
    y += 4.0 + rows * ROW;
    let label = format!(
        "{} · {}",
        palette::accent_name(current),
        palette::hex(current)
    );
    p.centered(r, &label, 12.0, WIDTH / 2.0, y + 6.0, MUTED);
    y += 22.0;
    p.separator(y);
    y += 14.0;

    // Tự gõ mã màu.
    let base = p.mid(b, 13.0, y + 8.0);
    p.text(b, "Custom color", 13.0, PAD + 2.0, base, FG);
    y += 22.0;
    let editing = ui.accent_input.as_deref();
    let typed = editing.and_then(palette::parse_hex);
    let fw = WIDTH - 2.0 * PAD - APPLY_W - 8.0;
    let field_hit = PanelHit::AccentField;
    if editing.is_some() {
        p.round_rect(PAD - 1.0, y - 1.0, fw + 2.0, FIELD_H + 2.0, 9.0, accent());
    }
    let bg = if editing.is_none() && p.hovered(field_hit) {
        HOVER
    } else {
        FIELD
    };
    p.round_rect(PAD, y, fw, FIELD_H, 8.0, bg);
    // Màu đang gõ (hay màu đang dùng) ở đầu ô.
    let dot = 18.0;
    let dot_color = typed.unwrap_or(if editing.is_some() { LINE } else { current });
    p.round_rect(
        PAD + 10.0,
        y + (FIELD_H - dot) / 2.0,
        dot,
        dot,
        dot / 2.0,
        dot_color,
    );
    let text = match editing {
        Some(t) => format!("#{t}|"),
        None => palette::hex(current),
    };
    let base = p.mid(r, 13.0, y + FIELD_H / 2.0);
    p.text(
        r,
        &text,
        13.0,
        PAD + 10.0 + dot + 10.0,
        base,
        if editing.is_some() { FG } else { MUTED },
    );
    p.region(PAD, y, fw, FIELD_H, field_hit);
    // Nút Apply: dùng được khi mã đang gõ hợp lệ.
    let ax = WIDTH - PAD - APPLY_W;
    let apply_hit = PanelHit::AccentApply;
    let ok = typed.is_some();
    let (abg, afg) = match (ok, p.hovered(apply_hit)) {
        (true, false) => (
            typed.map_or(accent(), |c| c),
            typed.map_or(on_accent(), on_color),
        ),
        (true, true) => (FG, SURFACE),
        (false, _) => (FIELD, DIM),
    };
    p.round_rect(ax, y, APPLY_W, FIELD_H, 8.0, abg);
    p.centered(b, "Apply", 12.0, ax + APPLY_W / 2.0, y + FIELD_H / 2.0, afg);
    if ok {
        p.region(ax, y, APPLY_W, FIELD_H, apply_hit);
    }
    y += FIELD_H + 10.0;
    let (hint, color) = match editing {
        Some(t) if !t.is_empty() && !ok => ("Type 3 or 6 hex digits, e.g. 3daee9", MUTED),
        Some(_) => ("Enter to apply · Esc to cancel", DIM),
        None => ("Click the field to type a hex code", DIM),
    };
    let hint = p.fit(r, hint, 11.0, WIDTH - 2.0 * PAD);
    let base = p.mid(r, 11.0, y + 6.0);
    p.text(r, &hint, 11.0, PAD + 2.0, base, color);
    y + 16.0 + PAD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_fit_in_two_rows() {
        assert_eq!(ACCENT_PRESETS.len().div_ceil(COLS), 2);
        let gap = (WIDTH - 2.0 * PAD - COLS as f32 * SWATCH) / (COLS as f32 - 1.0);
        assert!(gap >= 12.0, "vòng chọn không chạm ô bên cạnh");
    }
}
