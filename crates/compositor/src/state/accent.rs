//! Màu nhấn của theme (trung tâm điều khiển → Accent color, hay `accent = …` trong cấu hình): viền
//! cửa sổ đang chọn, vạch kéo chia ô, khung xem trước do compositor vẽ; thanh bar, menu, bảng mức
//! do bar vẽ (bar nhận màu qua `ipc::State::accent`); màn khoá, tre-perf đọc cấu hình lúc mở.
//!
//! Method của `Comp` ở đây: `set_accent`.

use ui_kit::palette;

use super::Comp;

impl Comp {
    /// Đổi màu nhấn thành `color` (`#3daee9`, `3daee9`, `#3ae`): vẽ lại, ghi vào cấu hình, báo mọi bar.
    pub fn set_accent(&mut self, color: &str) {
        let Some(rgb) = palette::parse_hex(color) else {
            eprintln!("Màu nhấn không hợp lệ: {color:?}");
            return;
        };
        if rgb != palette::accent() {
            palette::set_accent(rgb);
            self.config.accent = Some(rgb);
            // Không có dấu #: trong file cấu hình, # mở đầu ghi chú.
            if let Err(e) = crate::domain::config::save_value("accent", &palette::hex(rgb)[1..]) {
                eprintln!("Không ghi được màu nhấn vào cấu hình: {e}");
            }
            self.queue_redraw();
        }
        // Báo cả khi không đổi: bar vừa chọn đã tự đổi, các bar khác (và chính nó) khớp lại.
        self.broadcast();
    }
}
