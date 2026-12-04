//! `tre --accent`: in màu nhấn đang dùng và bảng màu chọn sẵn; `tre --accent 3daee9` (hay tên trong
//! bảng, ví dụ `blue`) đổi màu nhấn của phiên đang chạy (như trang Accent color của trung tâm điều khiển).

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use ui_kit::palette;

pub fn cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(value) = args.first() else {
        palette::load_accent();
        let current = palette::accent();
        let mut text = format!("{} {}\n\n", palette::hex(current), palette::accent_name(current));
        for (name, c) in palette::ACCENT_PRESETS {
            text += &format!("  {} {name}\n", palette::hex(c));
        }
        print(&text);
        return Ok(());
    };
    let rgb = palette::ACCENT_PRESETS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(value))
        .map(|(_, c)| *c)
        .or_else(|| palette::parse_hex(value))
        .ok_or_else(|| format!("'{value}' không phải mã màu (ví dụ 3daee9) hay tên trong bảng (tre --accent để xem)"))?;
    let path = ipc::discover_running().ok_or("không tìm thấy phiên TRE đang chạy (socket IPC)")?;
    let mut stream = UnixStream::connect(&path)?;
    stream.write_all(ipc::encode(&ipc::Command::SetAccent { color: palette::hex(rgb) }).as_bytes())?;
    // Đóng ngay thì compositor có thể chưa kịp đọc lệnh.
    std::thread::sleep(Duration::from_millis(300));
    print(&format!("{} {}\n", palette::hex(rgb), palette::accent_name(rgb)));
    Ok(())
}

/// In ra stdout, bỏ qua lỗi: đầu kia đóng sớm (`| head`) thì `println!` làm chương trình sập.
fn print(text: &str) {
    let _ = std::io::stdout().write_all(text.as_bytes());
}
