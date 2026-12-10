//! Bo góc cả ảnh (bảng nổi có viền) và trộn ảnh trong suốt lên nền.

use std::ops::Range;

use textrender::{Canvas, Rgb};

/// Ảnh RGB thành BGRA (Argb8888 little-endian, đã nhân với độ trong suốt) bo góc `radius` (pixel
/// logic) và viền `border` dày 1 pixel logic sát mép trong.
pub fn rounded_argb(c: &Canvas, scale: f32, radius: f32, border: Rgb) -> Vec<u8> {
    let mut out = vec![0; c.pixels.len() / 3 * 4];
    rounded_argb_rows(c, scale, radius, border, 0..c.height, &mut out);
    out
}

/// Như [`rounded_argb`] nhưng chỉ tính lại các hàng `rows` của ảnh, ghi vào đúng chỗ của chúng trong
/// `out` (ảnh BGRA cả bảng): vẽ lại riêng một thành phần thì chỉ đổi các hàng nó chiếm.
pub fn rounded_argb_rows(c: &Canvas, scale: f32, radius: f32, border: Rgb, rows: Range<u32>, out: &mut [u8]) {
    let (w, h) = (c.width as f32, c.height as f32);
    let r = radius * scale;
    let bw = scale.round().max(1.0);
    // Điểm cách mép ít nhất `bw + 0.5` và không nằm trong ô vuông góc bo thì giữ nguyên màu, đục
    // (d ≤ −(bw + 0.5) nên alpha = 1, edge = 0): chép thẳng, không cần tính khoảng cách. Tính đủ cho
    // mọi điểm của bảng điều khiển tốn ~17 ms trên i5-2450M.
    let inner = bw + 0.5;
    let stride = c.width as usize;
    for row in rows.start..rows.end.min(c.height) {
        let line = &c.pixels[row as usize * stride * 3..(row as usize + 1) * stride * 3];
        let dst = &mut out[row as usize * stride * 4..(row as usize + 1) * stride * 4];
        let y = row as f32 + 0.5;
        let dy = y.min(h - y);
        // Khoảng cách tới mép trái/phải cần có để chép thẳng (vô hạn: cả hàng phải tính).
        let need = if dy < inner {
            f32::INFINITY
        } else if dy < r {
            r.max(inner)
        } else {
            inner
        };
        for (col, (px, o)) in line.as_chunks::<3>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()).enumerate() {
            let x = col as f32 + 0.5;
            *o = if x.min(w - x) >= need { [px[2], px[1], px[0], 255] } else { edge_pixel(px, x, y, w, h, r, bw, border) };
        }
    }
}

/// Một điểm sát mép hay trong góc bo: độ trong suốt theo khoảng cách có dấu tới hình chữ nhật bo
/// góc, trộn với viền dày `bw` pixel sát mép trong.
#[allow(clippy::too_many_arguments)]
fn edge_pixel(px: &[u8], x: f32, y: f32, w: f32, h: f32, r: f32, bw: f32, border: Rgb) -> [u8; 4] {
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
    [
        (rgb[2] * alpha).round() as u8,
        (rgb[1] * alpha).round() as u8,
        (rgb[0] * alpha).round() as u8,
        (alpha * 255.0).round() as u8,
    ]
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

    /// Cách cũ: tính đủ cho mọi điểm. Cách nhanh phải cho ra đúng từng byte như vậy.
    fn rounded_argb_reference(c: &Canvas, scale: f32, radius: f32, border: Rgb) -> Vec<u8> {
        let (w, h) = (c.width as f32, c.height as f32);
        let (r, bw) = (radius * scale, scale.round().max(1.0));
        let mut out = Vec::new();
        for (i, px) in c.pixels.chunks_exact(3).enumerate() {
            let (x, y) = ((i as u32 % c.width) as f32 + 0.5, (i as u32 / c.width) as f32 + 0.5);
            out.extend_from_slice(&edge_pixel(px, x, y, w, h, r, bw, border));
        }
        out
    }

    #[test]
    fn fast_copy_matches_full_computation() {
        for &(cw, ch, scale, radius) in &[(40, 40, 1.0, 10.0), (397, 611, 1.0, 14.0), (500, 760, 1.25, 14.0), (596, 917, 1.5, 14.0), (64, 20, 2.0, 14.0), (30, 30, 1.0, 0.0)] {
            let mut c = Canvas::new(cw, ch, [0, 0, 0]);
            for (i, b) in c.pixels.iter_mut().enumerate() {
                *b = (i.wrapping_mul(2654435761) >> 7) as u8;
            }
            let fast = rounded_argb(&c, scale, radius, [61, 220, 132]);
            let reference = rounded_argb_reference(&c, scale, radius, [61, 220, 132]);
            assert!(fast == reference, "{cw}x{ch} scale {scale} radius {radius}");
            // Tính lại vài hàng giữa ảnh trên một bản khác: đúng các hàng đó, hàng khác không đụng tới.
            let mut part = vec![7u8; fast.len()];
            let rows = ch / 3..ch / 3 + 5;
            rounded_argb_rows(&c, scale, radius, [61, 220, 132], rows.clone(), &mut part);
            let (a, b) = (rows.start as usize * cw as usize * 4, rows.end as usize * cw as usize * 4);
            assert!(part[a..b] == reference[a..b] && part[..a].iter().chain(&part[b..]).all(|&v| v == 7));
        }
    }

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
