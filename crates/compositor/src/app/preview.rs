//! Ảnh xem trước giao diện trên máy không phải Linux (`compositor --preview-titlebar anh.png`).

/// Ảnh xem trước các trạng thái của thanh tiêu đề, xếp chồng (chỉ để xem trên máy phát triển).
pub fn titlebar(path: &str, scale: f32) {
    use crate::ui::titlebar::{self, Button, Spec};
    let mut fonts = titlebar::Fonts::load();
    let spec = |title: &str, focused, maximized, hover| Spec {
        title: title.into(),
        width: 640,
        focused,
        maximized,
        hover,
        pressed: None,
    };
    let rows = [
        spec("~/dev/linux_distro — foot", true, false, None),
        spec("~/dev/linux_distro — foot", true, false, Some(Button::Close)),
        spec("Cài đặt hệ thống", true, true, Some(Button::Maximize)),
        spec("Một tiêu đề rất dài để xem thanh tiêu đề cắt bớt chữ thế nào khi không đủ chỗ", false, false, None),
    ];
    let gap = (8.0 * scale).round() as u32;
    let canvases: Vec<textrender::Canvas> = rows.iter().map(|s| titlebar::draw(fonts.as_mut(), s, scale)).collect();
    let width = canvases[0].width + 2 * gap;
    let height = canvases.iter().map(|c| c.height + gap).sum::<u32>() + gap;
    let mut out = textrender::Canvas::new(width, height, ui_kit::palette::WALLPAPER);
    let mut y = gap;
    for c in &canvases {
        out.blit(c, gap as i32, y as i32);
        y += c.height + gap;
    }
    ui_kit::png::save(path, &out);
    println!("{path}");
}
