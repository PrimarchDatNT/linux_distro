//! Nơi compositor vẽ ra: thẳng trên phần cứng (`backend::udev`) hay lồng trong cửa sổ của desktop
//! khác (`backend::winit`). `Comp` chỉ biết trait này, không biết backend nào đang chạy.

use std::any::Any;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::output::{Mode, Output};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::domain::config::ModeInfo;
use crate::render::cursor::PointerLook;
use crate::render::elements::Scene;

pub trait Backend: Any {
    /// Có gì đó trên màn hình có thể đã đổi: hẹn vẽ lại mọi màn hình. Backend tự vẽ liên tục
    /// (winit) thì bỏ qua.
    fn queue_redraw(&mut self);
    /// Vẽ màn hình `output` vào ảnh ẩn rồi đọc điểm ảnh ra (chụp màn hình cho Spectacle): rộng ×
    /// cao pixel thật, mỗi điểm ảnh 4 byte R, G, B, A, dòng trên cùng trước.
    fn capture(&mut self, output: &Output, scene: &Scene<'_>, pointer: Option<&PointerLook<'_>>) -> Result<(i32, i32, Vec<u8>), String>;
    /// App gửi ảnh nằm sẵn trên GPU (dmabuf): nhập được vào bộ vẽ không.
    fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool;
    /// App vừa gửi khung mới (`surface` là bề mặt gốc): nhớ để đầu lần vẽ tới chép ảnh của nó lên GPU
    /// (app vẽ bằng CPU như Telegram, Konsole), một lần cho mọi commit từ lần vẽ trước. Backend tự vẽ
    /// liên tục (winit) thì để Smithay tự nhập lúc dựng cảnh.
    fn queue_import(&mut self, _surface: &WlSurface) {}
    /// Ctrl+Alt+F1…F12: sang TTY khác (chỉ khi chạy trên phần cứng).
    fn change_vt(&mut self, vt: i32);
    /// Đổi được màu màn hình (bảng gamma của card) cho Night Light không.
    fn gamma_supported(&self) -> bool {
        false
    }
    /// Night Light: nhân đỏ, xanh lá, xanh dương với các hệ số này (0–1, `[1, 1, 1]` là màu gốc)
    /// trên mọi màn hình, kể cả màn hình cắm sau.
    fn set_whitepoint(&mut self, _rgb: [f64; 3]) {}
    /// Tắt (`false`) hay bật lại (`true`) mọi màn hình, kể cả đèn nền. Lúc tắt không vẽ gì (xem
    /// `Comp::screens_off`); bật lại thì vẽ khung mới. Chạy lồng thì bỏ qua.
    fn set_screens_power(&mut self, _on: bool) {}
    /// Các chế độ hiển thị màn hình `output` nhận, theo thứ tự màn hình báo. Rỗng nếu backend không
    /// đổi được chế độ (chạy lồng: cỡ theo cửa sổ).
    fn output_modes(&self, _output: &Output) -> Vec<ModeInfo> {
        Vec::new()
    }
    /// Đổi chế độ hiển thị của `output` sang chế độ thứ `index` trong [`Backend::output_modes`]
    /// (đặt lại chế độ cho card màn hình lúc đang chạy). Trả về chế độ mới.
    fn set_mode(&mut self, _output: &Output, _index: usize) -> Result<Mode, String> {
        Err("chỉ đổi được chế độ hiển thị khi chạy thẳng trên phần cứng (chạy lồng thì kéo cỡ cửa sổ)".into())
    }
}

/// Chưa có backend (lúc mới dựng `Comp`, trước khi mở màn hình): không làm gì.
pub struct NoBackend;

impl Backend for NoBackend {
    fn queue_redraw(&mut self) {}

    fn capture(&mut self, _: &Output, _: &Scene<'_>, _: Option<&PointerLook<'_>>) -> Result<(i32, i32, Vec<u8>), String> {
        Err("chỉ chụp được khi chạy thẳng trên phần cứng".into())
    }

    fn import_dmabuf(&mut self, _: &Dmabuf) -> bool {
        false
    }

    fn change_vt(&mut self, _: i32) {}
}
