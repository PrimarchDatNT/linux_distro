//! Vẽ chữ và hình lên một ảnh theo pixel logic: mọi toạ độ, cỡ chữ nhân tỉ lệ màn hình `scale` khi
//! vẽ, vị trí làm tròn tới pixel thật để chữ không nhoè.

use textrender::{Canvas, Renderer, Rgb};

use crate::icon::{self, Icon};
use crate::text;

pub struct Painter<'a> {
    pub canvas: &'a mut Canvas,
    pub scale: f32,
}

impl<'a> Painter<'a> {
    pub fn new(canvas: &'a mut Canvas, scale: f32) -> Self {
        Self { canvas, scale }
    }

    /// Bề rộng chữ (pixel logic).
    pub fn measure(&self, r: &mut Renderer, s: &str, size: f32) -> f32 {
        text::measure(r, s, size, self.scale)
    }

    /// Chữ có đường chân chữ tại `baseline`; trả về bề rộng.
    pub fn text(&mut self, r: &mut Renderer, s: &str, size: f32, x: f32, baseline: f32, color: Rgb) -> f32 {
        let k = self.scale;
        self.canvas.draw_text_with(r, s, size * k, (x * k).round(), (baseline * k).round(), color) / k
    }

    /// Đường chân chữ để chữ nằm giữa theo chiều dọc quanh `cy`.
    pub fn mid(&self, r: &Renderer, size: f32, cy: f32) -> f32 {
        text::baseline(r, size, cy, self.scale)
    }

    /// Chữ bắt đầu từ `x`, nằm giữa theo chiều dọc quanh `cy`; trả về bề rộng.
    pub fn text_mid(&mut self, r: &mut Renderer, s: &str, size: f32, x: f32, cy: f32, color: Rgb) -> f32 {
        let base = self.mid(r, size, cy);
        self.text(r, s, size, x, base, color)
    }

    /// Chữ nằm giữa một hàng có tâm ở `center_px` pixel thật (đường chân chữ làm tròn theo pixel
    /// thật, để cả hàng thẳng nhau); trả về bề rộng.
    pub fn text_in_row(&mut self, r: &mut Renderer, s: &str, size: f32, x: f32, center_px: f32, color: Rgb) -> f32 {
        let px = size * self.scale;
        let baseline = text::baseline_px(r, px, center_px);
        self.canvas.draw_text_with(r, s, px, (x * self.scale).round(), baseline, color) / self.scale
    }

    /// Chữ căn giữa theo cả hai chiều quanh (cx, cy).
    pub fn centered(&mut self, r: &mut Renderer, s: &str, size: f32, cx: f32, cy: f32, color: Rgb) {
        let w = self.measure(r, s, size);
        let base = self.mid(r, size, cy);
        self.text(r, s, size, cx - w / 2.0, base, color);
    }

    /// Chữ căn giữa theo chiều ngang quanh `cx`, đường chân chữ tại `baseline`.
    pub fn centered_at(&mut self, r: &mut Renderer, s: &str, size: f32, cx: f32, baseline: f32, color: Rgb) {
        let w = self.measure(r, s, size);
        self.text(r, s, size, cx - w / 2.0, baseline, color);
    }

    /// Đồng hồ lớn `hh:mm` căn giữa quanh `cx` (màn khoá, màn đăng nhập). Font đơn cách (`mono`) cho
    /// dấu ":" rộng bằng một chữ số nên trông thưa; khép ô của nó lại còn khoảng một nửa cho hai bên
    /// cân (font tỉ lệ như Google Sans thì giữ nguyên).
    #[allow(clippy::too_many_arguments)]
    pub fn clock(&mut self, r: &mut Renderer, time: &str, size: f32, cx: f32, baseline: f32, mono: bool, color: Rgb) {
        let Some((hh, mm)) = time.split_once(':') else {
            self.centered_at(r, time, size, cx, baseline, color);
            return;
        };
        let (hh_w, colon_w, mm_w) = (self.measure(r, hh, size), self.measure(r, ":", size), self.measure(r, mm, size));
        let cell = if mono { colon_w * 0.55 } else { colon_w };
        let x = cx - (hh_w + cell + mm_w) / 2.0;
        self.text(r, hh, size, x, baseline, color);
        self.text(r, ":", size, x + hh_w - (colon_w - cell) / 2.0, baseline, color);
        self.text(r, mm, size, x + hh_w + cell, baseline, color);
    }

    /// Chữ kết thúc ở `x_end`, nằm giữa theo chiều dọc quanh `cy`.
    pub fn right(&mut self, r: &mut Renderer, s: &str, size: f32, x_end: f32, cy: f32, color: Rgb) {
        let w = self.measure(r, s, size);
        let base = self.mid(r, size, cy);
        self.text(r, s, size, x_end - w, base, color);
    }

    /// Hình chữ nhật bo góc `radius` (bán kính 0: góc vuông).
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgb) {
        let k = self.scale;
        self.canvas.fill_round_rect(x * k, y * k, w * k, h * k, radius * k, color);
    }

    /// Cắt bớt chữ cho vừa `max`, thêm "…" (xem [`text::fit`]).
    pub fn fit(&self, r: &mut Renderer, s: &str, size: f32, max: f32) -> String {
        text::fit(r, s, size, max, self.scale)
    }

    /// Như [`Painter::fit`], bỏ khoảng trắng trước "…" (xem [`text::fit_trimmed`]).
    pub fn fit_trimmed(&self, r: &mut Renderer, s: &str, size: f32, max: f32) -> String {
        text::fit_trimmed(r, s, size, max, self.scale)
    }

    /// Biểu tượng trong ô vuông cỡ `size` tại (x, y).
    pub fn icon(&mut self, icon: &Icon, x: f32, y: f32, size: f32) {
        self.icon_faded(icon, x, y, size, 1.0);
    }

    /// Như [`Painter::icon`], với độ đậm `opacity` (0 tới 1).
    pub fn icon_faded(&mut self, icon: &Icon, x: f32, y: f32, size: f32, opacity: f32) {
        let k = self.scale;
        icon::draw_icon_faded(self.canvas, icon, (x * k).round() as i32, (y * k).round() as i32, (size * k).round() as u32, opacity);
    }

    /// Ảnh vuông cỡ `size` tại (x, y), bo góc `radius`; góc bo hoà vào màu nền `bg`.
    pub fn image(&mut self, icon: &Icon, x: f32, y: f32, size: f32, radius: f32, bg: Rgb) {
        let k = self.scale;
        let (px, py, ps) = ((x * k).round() as i32, (y * k).round() as i32, (size * k).round() as u32);
        icon::draw_icon(self.canvas, icon, px, py, ps);
        let (half, rr) = (ps as f32 / 2.0, radius * k);
        let c = &mut *self.canvas;
        for yy in 0..ps {
            for xx in 0..ps {
                let qx = (xx as f32 + 0.5 - half).abs() - (half - rr);
                let qy = (yy as f32 + 0.5 - half).abs() - (half - rr);
                if qx <= 0.0 || qy <= 0.0 {
                    continue; // ngoài bốn góc bo
                }
                let a = (0.5 - (qx.hypot(qy) - rr)).clamp(0.0, 1.0);
                let (cx, cy) = (px + xx as i32, py + yy as i32);
                if cx < 0 || cy < 0 || cx as u32 >= c.width || cy as u32 >= c.height {
                    continue;
                }
                let o = ((cy as u32 * c.width + cx as u32) * 3) as usize;
                for ch in 0..3 {
                    let v = c.pixels[o + ch] as f32 * a + bg[ch] as f32 * (1.0 - a);
                    c.pixels[o + ch] = v.round() as u8;
                }
            }
        }
    }
}
