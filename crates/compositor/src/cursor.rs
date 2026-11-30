#![cfg(target_os = "linux")]
//! Hình con trỏ khi chạy trên phần cứng: lấy từ theme xcursor của máy (biến `XCURSOR_THEME`,
//! `XCURSOR_SIZE`). Có mũi tên thường và các hình co giãn / di chuyển (khe ở Desktop 2, mép và
//! thanh tiêu đề ở Desktop 3). Theme thiếu hình nào thì dùng mũi tên; không có theme thì tự vẽ một
//! mũi tên đơn giản. Theme thường có sẵn nhiều cỡ ảnh; màn hình tỉ lệ cao dùng ảnh lớn hơn cho nét.

use std::collections::HashMap;
use std::io::Read;

use xcursor::CursorTheme;
use xcursor::parser::{Image, parse_xcursor};

use crate::state::CursorShape;

/// Tên trong theme cho từng hình, tên mới (CSS) trước, tên X11 cũ sau.
fn names(shape: CursorShape) -> &'static [&'static str] {
    match shape {
        CursorShape::Default => &["default", "left_ptr"],
        CursorShape::ResizeH => &["col-resize", "ew-resize", "sb_h_double_arrow", "h_double_arrow"],
        CursorShape::ResizeV => &["row-resize", "ns-resize", "sb_v_double_arrow", "v_double_arrow"],
        CursorShape::Move => &["grabbing", "move", "fleur", "all-scroll"],
        CursorShape::ResizeNwse => &["nwse-resize", "size_fdiag", "bd_double_arrow", "bottom_right_corner"],
        CursorShape::ResizeNesw => &["nesw-resize", "size_bdiag", "fd_double_arrow", "bottom_left_corner"],
    }
}

const SHAPES: [CursorShape; 6] = [
    CursorShape::Default,
    CursorShape::ResizeH,
    CursorShape::ResizeV,
    CursorShape::Move,
    CursorShape::ResizeNwse,
    CursorShape::ResizeNesw,
];

pub struct Cursor {
    images: HashMap<CursorShape, Vec<Image>>,
    size: u32,
}

impl Cursor {
    pub fn load() -> Self {
        let theme_name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24);
        let theme = CursorTheme::load(&theme_name);
        let mut images = HashMap::new();
        for shape in SHAPES {
            if let Some(found) = names(shape).iter().find_map(|n| load_icon(&theme, n)) {
                images.insert(shape, found);
            }
        }
        if !images.contains_key(&CursorShape::Default) {
            eprintln!("Không nạp được theme con trỏ '{theme_name}', dùng mũi tên dự phòng.");
            images.insert(CursorShape::Default, vec![fallback(size)]);
        }
        Self { images, size }
    }

    /// Cỡ con trỏ tính bằng pixel logic (`XCURSOR_SIZE`, mặc định 24).
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Ảnh của hình `shape` gần với cỡ mong muốn nhất (bỏ qua hiệu ứng động của con trỏ).
    pub fn image(&self, shape: CursorShape, scale: u32) -> &Image {
        let want = (self.size * scale.max(1)) as i32;
        let list = self.images.get(&shape).or_else(|| self.images.get(&CursorShape::Default)).expect("luôn có mũi tên");
        list.iter().min_by_key(|i| (i.size as i32 - want).abs()).expect("luôn có ít nhất một ảnh")
    }
}

fn load_icon(theme: &CursorTheme, name: &str) -> Option<Vec<Image>> {
    let path = theme.load_icon(name)?;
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
