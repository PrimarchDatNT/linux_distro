//! Trang Accent color của trung tâm điều khiển: chọn màu trong bảng hay gõ mã màu, gửi
//! `ipc::Command::SetAccent` cho compositor (nó ghi cấu hình rồi báo lại mọi bar qua `State`).

use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use textrender::Rgb;
use ui_kit::palette;

use crate::model::accent as input;
use crate::model::clipboard::Content;
use crate::ui::panel::{Page, PanelHit};

use super::Bar;

impl Bar {
    pub(super) fn accent_click(&mut self, hit: PanelHit) {
        match hit {
            PanelHit::AccentOpen => {
                self.ui.page = Page::Accent;
                self.ui.accent_input = None;
            }
            PanelHit::AccentPreset(i) => {
                if let Some((_, c)) = palette::ACCENT_PRESETS.get(i) {
                    self.ui.accent_input = None;
                    self.set_accent(*c);
                }
            }
            PanelHit::AccentField => {
                if self.ui.accent_input.is_none() {
                    self.ui.accent_input = Some(String::new());
                }
            }
            PanelHit::AccentApply => self.accent_submit(),
            _ => {}
        }
    }

    /// Phím ở trang Accent color: gõ mã màu (gõ chữ số hệ 16 là bắt đầu gõ), Ctrl+V dán, Enter áp
    /// dụng. `false`: phím không dùng ở đây (Esc để `back` xử lý).
    pub(super) fn accent_key(&mut self, event: &KeyEvent) -> bool {
        let k = event.keysym;
        if k == Keysym::Escape {
            return false;
        }
        if self.mods.ctrl && (k == Keysym::v || k == Keysym::V) {
            let pasted = self
                .clip
                .history
                .items
                .first()
                .and_then(|e| match &e.content {
                    Content::Text(t) => input::from_paste(t),
                    _ => None,
                });
            if let Some(code) = pasted {
                self.ui.accent_input = Some(code);
            }
            return true;
        }
        if let Some(text) = self.ui.accent_input.as_mut() {
            return match k {
                Keysym::Return | Keysym::KP_Enter => {
                    self.accent_submit();
                    true
                }
                Keysym::BackSpace => {
                    text.pop();
                    true
                }
                _ => event.utf8.as_deref().is_some_and(|t| input::push(text, t)),
            };
        }
        // Chưa gõ: chữ số hệ 16 (hay #) mở ô gõ luôn.
        let mut text = String::new();
        if event
            .utf8
            .as_deref()
            .is_some_and(|t| input::push(&mut text, t))
        {
            self.ui.accent_input = Some(text);
            return true;
        }
        false
    }

    /// Áp dụng mã đang gõ (nếu hợp lệ).
    fn accent_submit(&mut self) {
        let Some(c) = self.ui.accent_input.as_deref().and_then(palette::parse_hex) else {
            return;
        };
        self.ui.accent_input = None;
        self.set_accent(c);
    }

    /// Đổi màu nhấn: vẽ lại ngay ở bar này, gửi compositor để lưu và báo các phần khác.
    fn set_accent(&mut self, c: Rgb) {
        palette::set_accent(c);
        self.link.send(ipc::Command::SetAccent {
            color: palette::hex(c),
        });
        self.redraw_all();
    }
}
