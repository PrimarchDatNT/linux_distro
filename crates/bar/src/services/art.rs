//! Ảnh bìa bài hát cho ô "đang phát": đọc từ địa chỉ trình phát nhạc gửi (`mpris:artUrl`).
//!
//! - `file://…` (Firefox, Chromium, mpv lưu ảnh vào máy): đọc thẳng.
//! - `http(s)://…` (Spotify): tải bằng `curl`, chỉ cho phép http/https (kể cả khi chuyển hướng),
//!   tối đa 6 giây và 10 MB.
//! - Đọc được PNG và JPEG; cắt lấy hình vuông ở giữa rồi thu về cỡ cần.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::PathBuf;

use ui_kit::Icon;

/// Ảnh lớn hơn chừng này thì bỏ.
const MAX_BYTES: usize = 10_000_000;

/// Đường dẫn trong địa chỉ `file://` (giải mã `%20`…).
pub fn path_from_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // file://localhost/… cũng là máy này.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// Đọc ảnh PNG hoặc JPEG.
pub fn decode(bytes: &[u8]) -> Option<Icon> {
    if bytes.starts_with(b"\x89PNG") {
        return crate::services::icons::decode_png(bytes.to_vec());
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut d = jpeg_decoder::Decoder::new(bytes);
        let pixels = d.decode().ok()?;
        let info = d.info()?;
        let (w, h) = (info.width as u32, info.height as u32);
        let rgba: Vec<u8> = match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => pixels.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            jpeg_decoder::PixelFormat::L8 => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            jpeg_decoder::PixelFormat::L16 => pixels.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], 255]).collect(),
            // CMYK (ảnh cho in ấn, hiếm): đổi gần đúng sang RGB.
            jpeg_decoder::PixelFormat::CMYK32 => pixels
                .chunks_exact(4)
                .flat_map(|p| {
                    let k = 255 - p[3] as u32;
                    let ch = |c: u8| ((255 - c as u32) * k / 255) as u8;
                    [ch(p[0]), ch(p[1]), ch(p[2]), 255]
                })
                .collect(),
        };
        return (rgba.len() == (w * h * 4) as usize).then_some(Icon { w, h, rgba });
    }
    None
}

/// Cắt hình vuông ở giữa rồi đổi về cỡ `size`×`size` (lấy trung bình các điểm ảnh khi thu nhỏ).
pub fn cover(icon: &Icon, size: u32) -> Icon {
    let side = icon.w.min(icon.h).max(1);
    let (x0, y0) = ((icon.w - side) / 2, (icon.h - side) / 2);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for ty in 0..size {
        let sy0 = y0 + ty * side / size;
        let sy1 = (y0 + (ty + 1) * side / size).max(sy0 + 1);
        for tx in 0..size {
            let sx0 = x0 + tx * side / size;
            let sx1 = (x0 + (tx + 1) * side / size).max(sx0 + 1);
            let mut sum = [0u32; 4];
            let mut n = 0;
            for sy in sy0..sy1.min(icon.h) {
                for sx in sx0..sx1.min(icon.w) {
                    let o = ((sy * icon.w + sx) * 4) as usize;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += icon.rgba[o + c] as u32;
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            rgba.extend(sum.map(|s| (s / n) as u8));
        }
    }
    Icon { w: size, h: size, rgba }
}

/// Lấy ảnh ở địa chỉ `url`, đổi về hình vuông `size`. Có thể chờ tải mạng vài giây: gọi ở luồng riêng.
pub fn load(url: &str, size: u32) -> Option<Icon> {
    let bytes = if let Some(path) = path_from_url(url) {
        let meta = std::fs::metadata(&path).ok()?;
        if meta.len() as usize > MAX_BYTES {
            return None;
        }
        std::fs::read(path).ok()?
    } else if url.starts_with("https://") || url.starts_with("http://") {
        let out = std::process::Command::new("curl")
            .args(["-sfL", "--max-time", "6", "--max-filesize", "10000000"])
            .args(["--proto", "=http,https", "--proto-redir", "=http,https", url])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() || out.stdout.len() > MAX_BYTES {
            return None;
        }
        out.stdout
    } else {
        return None;
    };
    Some(cover(&decode(&bytes)?, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(path_from_url("file:///home/u/Nh%E1%BA%A1c/b%C3%ACa%201.jpg"), Some(PathBuf::from("/home/u/Nhạc/bìa 1.jpg")));
        assert_eq!(path_from_url("file://localhost/tmp/a.png"), Some(PathBuf::from("/tmp/a.png")));
        assert_eq!(path_from_url("https://i.scdn.co/image/ab67"), None);
        assert_eq!(path_from_url("file://may-khac/tmp/a.png"), None);
        assert_eq!(path_from_url("file:///tmp/h%ZZ"), None, "mã % hỏng thì bỏ");
    }

    #[test]
    fn decodes_png_and_jpeg_and_crops_to_a_square() {
        // PNG 4×2: nửa trái đỏ, nửa phải xanh.
        let mut png_bytes = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png_bytes, 4, 2);
            e.set_color(png::ColorType::Rgb);
            let row = [255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255];
            e.write_header().unwrap().write_image_data(&[row, row].concat()).unwrap();
        }
        let img = decode(&png_bytes).unwrap();
        assert_eq!((img.w, img.h), (4, 2));
        // Hình vuông ở giữa (cột 1–2): một nửa đỏ, một nửa xanh.
        let sq = cover(&img, 2);
        assert_eq!((sq.w, sq.h), (2, 2));
        assert_eq!(&sq.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&sq.rgba[4..8], &[0, 0, 255, 255]);
        // JPEG 16×16 xám (tạo bằng ffmpeg), thu về 8×8.
        let jpg = include_bytes!("../../testdata/gray16.jpg");
        let img = decode(jpg).unwrap();
        assert_eq!((img.w, img.h), (16, 16));
        let sq = cover(&img, 8);
        assert!((sq.rgba[0] as i32 - 128).abs() < 8 && sq.rgba[3] == 255, "{:?}", &sq.rgba[..4]);
        assert!(decode(b"GIF89a").is_none());
    }
}
