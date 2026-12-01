//! Ảnh biểu tượng (app trong khay, app trên tab, ảnh bìa bài hát) và cách vẽ thu nhỏ vào ô vuông.

use textrender::Canvas;

/// Ảnh RGBA đã nhân với độ trong suốt (premultiplied), theo hàng.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Icon {
    /// Từ ảnh ARGB32 thứ tự byte mạng (big-endian) của StatusNotifierItem (IconPixmap).
    pub fn from_argb_be(w: i32, h: i32, data: &[u8]) -> Option<Self> {
        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        if w == 0 || h == 0 || data.len() < (w * h * 4) as usize {
            return None;
        }
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for px in data.chunks_exact(4).take((w * h) as usize) {
            let (a, r, g, b) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
            rgba.extend_from_slice(&[(r * a / 255) as u8, (g * a / 255) as u8, (b * a / 255) as u8, a as u8]);
        }
        Some(Self { w, h, rgba })
    }

    /// Từ ảnh RGBA thường (chưa nhân độ trong suốt), ví dụ PNG.
    pub fn from_straight_rgba(w: u32, h: u32, mut rgba: Vec<u8>) -> Option<Self> {
        if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
            return None;
        }
        rgba.truncate((w * h * 4) as usize);
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = (*c as u32 * a / 255) as u8;
            }
        }
        Some(Self { w, h, rgba })
    }
}

/// Vẽ biểu tượng vào ô vuông `size` pixel tại (x, y) của `canvas`, thu nhỏ bằng cách lấy trung bình
/// vùng (mịn hơn lấy điểm gần nhất), trộn theo độ trong suốt.
pub fn draw_icon(canvas: &mut Canvas, icon: &Icon, x: i32, y: i32, size: u32) {
    draw_icon_faded(canvas, icon, x, y, size, 1.0);
}

/// Như `draw_icon`, với độ đậm `opacity` (0 = trong suốt, 1 = như ảnh gốc).
pub fn draw_icon_faded(canvas: &mut Canvas, icon: &Icon, x: i32, y: i32, size: u32, opacity: f32) {
    if size == 0 || opacity <= 0.0 {
        return;
    }
    let fade = (opacity.min(1.0) * 256.0) as u32;
    // Giữ tỉ lệ khung hình, căn giữa trong ô.
    let k = (size as f32 / icon.w as f32).min(size as f32 / icon.h as f32);
    let (dw, dh) = (((icon.w as f32 * k).round() as u32).max(1), ((icon.h as f32 * k).round() as u32).max(1));
    let (ox, oy) = (x + (size - dw) as i32 / 2, y + (size - dh) as i32 / 2);
    let (sx, sy) = (icon.w as f32 / dw as f32, icon.h as f32 / dh as f32);
    for dy in 0..dh {
        let py = oy + dy as i32;
        if py < 0 || py >= canvas.height as i32 {
            continue;
        }
        let (y0, y1) = ((dy as f32 * sy) as u32, (((dy + 1) as f32 * sy).ceil() as u32).min(icon.h).max(1));
        for dx in 0..dw {
            let px = ox + dx as i32;
            if px < 0 || px >= canvas.width as i32 {
                continue;
            }
            let (x0, x1) = ((dx as f32 * sx) as u32, (((dx + 1) as f32 * sx).ceil() as u32).min(icon.w).max(1));
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for yy in y0..y1.max(y0 + 1) {
                for xx in x0..x1.max(x0 + 1) {
                    let i = ((yy.min(icon.h - 1) * icon.w + xx.min(icon.w - 1)) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += icon.rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let a = acc[3] / n * fade / 256;
            if a == 0 {
                continue;
            }
            let o = ((py as u32 * canvas.width + px as u32) * 3) as usize;
            for c in 0..3 {
                let src = acc[c] / n * fade / 256;
                let dst = canvas.pixels[o + c] as u32;
                canvas.pixels[o + c] = (src + dst * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_pixmap_is_premultiplied() {
        // Một điểm đỏ nửa trong suốt: A=128, R=255.
        let icon = Icon::from_argb_be(1, 1, &[128, 255, 0, 0]).unwrap();
        assert_eq!(icon.rgba, vec![128, 0, 0, 128]);
        assert!(Icon::from_argb_be(2, 2, &[0; 4]).is_none(), "thiếu dữ liệu");
        let png = Icon::from_straight_rgba(1, 1, vec![255, 255, 255, 51]).unwrap();
        assert_eq!(png.rgba, vec![51, 51, 51, 51]);
    }

    #[test]
    fn icons_are_scaled_into_the_canvas() {
        // Ảnh 4×4 trắng đục, vẽ vào ô 2×2 trên nền đen.
        let icon = Icon { w: 4, h: 4, rgba: vec![255; 64] };
        let mut c = Canvas::new(4, 4, [0, 0, 0]);
        draw_icon(&mut c, &icon, 1, 1, 2);
        assert_eq!(&c.pixels[((1 * 4 + 1) * 3) as usize..][..3], &[255, 255, 255]);
        assert_eq!(&c.pixels[0..3], &[0, 0, 0]);
        draw_icon_faded(&mut c, &icon, 0, 0, 1, 0.0);
        assert_eq!(&c.pixels[0..3], &[0, 0, 0], "trong suốt hẳn thì không vẽ");
    }
}
