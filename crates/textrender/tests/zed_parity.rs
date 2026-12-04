//! Chữ của `Settings::ZED_LCD` phải ra đúng điểm ảnh như terminal của Zed.
//!
//! `data/zed-terminal-188x20.rgb` là một đoạn ảnh chụp màn hình thật (RGB 8 bit, 188 × 20) của
//! terminal Zed 1.31 trên lapHP (wgpu/GL, màn LVDS 1366×768, tỉ lệ 1): dòng "A signal 2 (Interrupt"
//! bằng RobotoMono Nerd Font Medium cỡ 15 px, chữ #e8e8e8 trên nền #252525, chữ đầu ở x = 1, chân
//! chữ y = 15. Chỉ so được với đúng file font lúc chụp (gói `ttf-roboto-mono-nerd` của Arch, 2 565 708
//! byte); máy không có file đó thì bỏ qua.

use textrender::{Canvas, Font, Renderer, Settings};

const ZED: &[u8] = include_bytes!("data/zed-terminal-188x20.rgb");
const FONT_LEN: u64 = 2_565_708;

fn font_from_capture() -> Option<Font> {
    let mut paths = vec![std::path::PathBuf::from("/usr/share/fonts/TTF/RobotoMonoNerdFont-Medium.ttf")];
    if let Some(dir) = std::env::var_os("TRE_FONT_DIR") {
        paths.insert(0, std::path::PathBuf::from(dir).join("RobotoMonoNerdFont-Medium.ttf"));
    }
    let path = paths.into_iter().find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == FONT_LEN))?;
    Font::from_file(path, 0).ok().flatten()
}

#[test]
fn matches_zed_terminal_pixels() {
    let Some(font) = font_from_capture() else {
        eprintln!("bỏ qua: không có RobotoMonoNerdFont-Medium.ttf đúng bản lúc chụp");
        return;
    };
    let (w, h) = (188, 20);
    let mut c = Canvas::new(w, h, [0x25; 3]);
    let mut r = Renderer::new(font, Settings::ZED_LCD);
    c.draw_text_with(&mut r, "A signal 2 (Interrupt", 15.0, 1.0, 15.0, [0xe8; 3]);
    // Zed trộn trên GPU bằng số thực, màu chữ đi qua HSLA: chênh tối đa 2/255 do làm tròn.
    let worst = c.pixels.iter().zip(ZED).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
    assert!(worst <= 2, "lệch tới {worst}/255 so với Zed");
    // Và có viền màu thật (không phải khử răng cưa xám).
    assert!(c.pixels.chunks(3).any(|p| p[0].abs_diff(p[2]) > 60));
}
