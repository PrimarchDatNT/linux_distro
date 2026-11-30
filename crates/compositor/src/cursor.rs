#![cfg(target_os = "linux")]
//! Hình con trỏ mặc định khi chạy trên phần cứng: lấy từ theme xcursor của máy (biến
//! `XCURSOR_THEME`, `XCURSOR_SIZE`), không có thì tự vẽ một mũi tên đơn giản. Theme thường có
//! sẵn nhiều cỡ ảnh; màn hình tỉ lệ cao dùng ảnh lớn hơn cho nét.

use std::io::Read;

use xcursor::CursorTheme;
use xcursor::parser::{Image, parse_xcursor};

pub struct Cursor {
    images: Vec<Image>,
    size: u32,
}

impl Cursor {
    pub fn load() -> Self {
        let theme = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24);
        let images = load_icon(&CursorTheme::load(&theme)).unwrap_or_else(|| {
            eprintln!("Không nạp được theme con trỏ '{theme}', dùng mũi tên dự phòng.");
            vec![fallback(size)]
        });
        Self { images, size }
    }

    /// Cỡ con trỏ tính bằng pixel logic (`XCURSOR_SIZE`, mặc định 24).
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Ảnh con trỏ gần với cỡ mong muốn nhất (bỏ qua hiệu ứng động của con trỏ).
    pub fn image(&self, scale: u32) -> &Image {
        let want = (self.size * scale.max(1)) as i32;
        self.images.iter().min_by_key(|i| (i.size as i32 - want).abs()).expect("luôn có ít nhất một ảnh")
    }
}

fn load_icon(theme: &CursorTheme) -> Option<Vec<Image>> {
    let path = theme.load_icon("default").or_else(|| theme.load_icon("left_ptr"))?;
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.read_to_end(&mut data).ok()?;
    parse_xcursor(&data).filter(|images| !images.is_empty())
}

/// Mũi tên trắng viền đen, cỡ `size`, đầu nhọn ở góc trên trái.
fn fallback(size: u32) -> Image {
    let s = size.max(16);
    let mut px = vec![0u8; (s * s * 4) as usize];
    for y in 0..s {
        for x in 0..s {
            // Tam giác vuông: rộng dần theo chiều dọc tới 2/3 cỡ, thêm một cán ngắn.
            let fy = y as f32 / s as f32;
            let fx = x as f32 / s as f32;
            let in_head = fy < 0.72 && fx <= fy * 0.62;
            let in_tail = (0.45..0.95).contains(&fy) && (fx - (fy - 0.45) * 0.55 - 0.18).abs() < 0.07;
            if !(in_head || in_tail) {
                continue;
            }
            let edge = {
                let fy2 = (y as f32 + 1.5) / s as f32;
                let fx2 = (x as f32 + 1.5) / s as f32;
                x == 0 || fx2 > fy * 0.62 && in_head && !in_tail || fy2 >= 0.72 && in_head && !in_tail
            };
            let v = if edge { 0 } else { 255 };
            let i = ((y * s + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    Image {
        size: s,
        width: s,
        height: s,
        xhot: 0,
        yhot: 0,
        delay: 0,
        pixels_rgba: px.clone(),
        pixels_argb: px,
    }
}
