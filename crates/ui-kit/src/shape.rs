//! Bo góc cả ảnh (bảng nổi có viền) và trộn ảnh trong suốt lên nền.

use textrender::{Canvas, Rgb};

/// Ảnh RGB thành BGRA (Argb8888 little-endian, đã nhân với độ trong suốt) bo góc `radius` (pixel
/// logic) và viền `border` dày 1 pixel logic sát mép trong.
pub fn rounded_argb(c: &Canvas, scale: f32, radius: f32, border: Rgb) -> Vec<u8> {
    let (w, h) = (c.width as f32, c.height as f32);
    let r = radius * scale;
    let bw = scale.round().max(1.0);
    let mut out = Vec::with_capacity(c.pixels.len() / 3 * 4);
    for (i, px) in c.pixels.chunks_exact(3).enumerate() {
        let (x, y) = ((i as u32 % c.width) as f32 + 0.5, (i as u32 / c.width) as f32 + 0.5);
        // Khoảng cách có dấu tới hình chữ nhật bo góc (âm là bên trong).
        let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
        let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        let alpha = (0.5 - d).clamp(0.0, 1.0);
        // Viền: dải `bw` pixel sát mép trong.
        let edge = ((d + bw) + 0.5).clamp(0.0, 1.0);
        let mut rgb = [0f32; 3];
        for ch in 0..3 {
            rgb[ch] = px[ch] as f32 * (1.0 - edge) + border[ch] as f32 * edge;
        }
        out.extend_from_slice(&[
            (rgb[2] * alpha).round() as u8,
            (rgb[1] * alpha).round() as u8,
            (rgb[0] * alpha).round() as u8,
            (alpha * 255.0).round() as u8,
        ]);
    }
    out
}

/// Đặt ảnh BGRA đã nhân độ trong suốt (như [`rounded_argb`] trả về) rộng `w` lên `out` tại (x0, y0).
pub fn blend_premultiplied(out: &mut Canvas, argb: &[u8], w: u32, x0: u32, y0: u32) {
    for (i, px) in argb.chunks_exact(4).enumerate() {
        let (x, y) = (i as u32 % w + x0, i as u32 / w + y0);
        let o = ((y * out.width + x) * 3) as usize;
        let a = px[3] as f32 / 255.0;
        for (ch, src) in [px[2], px[1], px[0]].iter().enumerate() {
            out.pixels[o + ch] = (*src as f32 + out.pixels[o + ch] as f32 * (1.0 - a)).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_transparent_and_center_opaque() {
        let c = Canvas::new(40, 40, [10, 20, 30]);
        let argb = rounded_argb(&c, 1.0, 10.0, [200, 200, 200]);
        assert_eq!(argb[3], 0, "góc trên trái trong suốt");
        let mid = ((20 * 40 + 20) * 4) as usize;
        assert_eq!(&argb[mid..mid + 4], &[30, 20, 10, 255], "giữa ảnh giữ nguyên màu, đục");
        let edge = ((20 * 40) * 4) as usize;
        assert_eq!(&argb[edge..edge + 3], &[200, 200, 200], "mép trái là viền");
        let mut out = Canvas::new(40, 40, [0, 0, 0]);
        blend_premultiplied(&mut out, &argb, 40, 0, 0);
        assert_eq!(&out.pixels[((20 * 40 + 20) * 3) as usize..][..3], &[10, 20, 30]);
    }
}
