//! Ghi ảnh xem trước ra file PNG.

use textrender::Canvas;

/// Ghi `canvas` (RGB) ra file PNG `path`. Lỗi thì dừng chương trình (chỉ dùng cho ảnh xem trước).
pub fn save(path: &str, canvas: &Canvas) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, canvas.width, canvas.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&canvas.pixels)).expect("ghi PNG");
}
