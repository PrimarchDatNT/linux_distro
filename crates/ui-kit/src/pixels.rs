//! Đổi ảnh RGB sang định dạng bộ đệm của Wayland.

use textrender::Canvas;

/// Chép ảnh vào bộ đệm Xrgb8888 / Argb8888 đục (little-endian: B, G, R, 0xff).
pub fn write_bgrx(canvas: &Canvas, dst: &mut [u8]) {
    for (dst, src) in dst.chunks_exact_mut(4).zip(canvas.pixels.chunks_exact(3)) {
        dst.copy_from_slice(&[src[2], src[1], src[0], 0xff]);
    }
}

/// Như [`write_bgrx`], trả về bộ đệm mới.
pub fn to_bgrx(canvas: &Canvas) -> Vec<u8> {
    let mut out = vec![0; canvas.pixels.len() / 3 * 4];
    write_bgrx(canvas, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_to_bgr_and_fills_alpha() {
        let mut c = Canvas::new(2, 1, [1, 2, 3]);
        c.pixels[3..6].copy_from_slice(&[4, 5, 6]);
        assert_eq!(to_bgrx(&c), [3, 2, 1, 255, 6, 5, 4, 255]);
        let mut pool = [9u8; 12];
        write_bgrx(&c, &mut pool);
        assert_eq!(pool[8..], [9, 9, 9, 9], "bộ đệm dư (làm tròn lên) giữ nguyên");
    }
}
