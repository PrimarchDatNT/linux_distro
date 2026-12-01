//! Tìm file font theo họ và độ đậm bằng `fc-match` của fontconfig, cùng cách app Qt và GTK tìm font,
//! nên ra đúng file mà các app đang dùng (kể cả luật riêng trong `~/.config/fontconfig`).
//! Máy không có `fc-match` (macOS) thì không tìm được, giao diện dùng font khác.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `fc-match` chậm hơn mức này (fontconfig đang dựng lại bộ đệm sau khi cài nhiều font) thì bỏ, để
/// màn khoá hay thanh bar không phải đợi.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// File font (đường dẫn, số thứ tự font trong file `.ttc`) của họ `family` ở độ đậm `weight` (thang
/// OpenType 100…900). `None` nếu không chạy được `fc-match` hoặc máy không có họ font đó (fontconfig
/// đưa một font khác ra thay).
pub fn find(family: &str, weight: f32, italic: bool) -> Option<(PathBuf, u32)> {
    let mut child = Command::new("fc-match")
        .arg("--format=%{file}\n%{index}\n%{family}\n")
        .arg(pattern(family, weight, italic))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            Ok(Some(_)) => return None,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    parse_match(&out, family)
}

/// Mẫu tìm của fontconfig: `họ:weight=…[:slant=100]`, họ font có ký tự đặc biệt thì thêm `\`.
fn pattern(family: &str, weight: f32, italic: bool) -> String {
    let mut p = String::new();
    for ch in family.chars() {
        if matches!(ch, '\\' | '-' | ':' | ',') {
            p.push('\\');
        }
        p.push(ch);
    }
    p += &format!(":weight={}", fc_weight(weight).round() as i32);
    if italic {
        p += ":slant=100";
    }
    p
}

/// Độ đậm thang OpenType sang thang của fontconfig (400 → 80, 500 → 100, 700 → 200), nội suy giữa
/// các mốc như `FcWeightFromOpenTypeDouble`.
fn fc_weight(ot: f32) -> f32 {
    const MAP: [(f32, f32); 12] = [
        (100.0, 0.0),
        (200.0, 40.0),
        (300.0, 50.0),
        (350.0, 55.0),
        (380.0, 75.0),
        (400.0, 80.0),
        (500.0, 100.0),
        (600.0, 180.0),
        (700.0, 200.0),
        (800.0, 205.0),
        (900.0, 210.0),
        (1000.0, 215.0),
    ];
    let ot = ot.clamp(100.0, 1000.0);
    let i = MAP.iter().position(|&(o, _)| o >= ot).unwrap_or(MAP.len() - 1).max(1);
    let ((o0, f0), (o1, f1)) = (MAP[i - 1], MAP[i]);
    f0 + (f1 - f0) * (ot - o0) / (o1 - o0)
}

/// Đọc kết quả `fc-match` (file, số thứ tự, các tên họ cách nhau bằng dấu phẩy). Họ trả về không
/// khớp `family` nghĩa là máy không có font đó. Font biến thiên ghi thêm số thứ tự bản dựng sẵn ở
/// 16 bit cao, bỏ đi (độ đậm đặt bằng trục `wght`).
fn parse_match(out: &str, family: &str) -> Option<(PathBuf, u32)> {
    let mut lines = out.lines();
    let (file, index, families) = (lines.next()?.trim(), lines.next()?.trim(), lines.next()?);
    let index: u32 = index.parse().ok()?;
    let same = families.split(',').any(|f| f.trim().eq_ignore_ascii_case(family));
    (!file.is_empty() && same).then(|| (PathBuf::from(file), index & 0xffff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_like_fontconfig() {
        assert_eq!(fc_weight(400.0), 80.0);
        assert_eq!(fc_weight(500.0), 100.0);
        assert_eq!(fc_weight(700.0), 200.0);
        assert_eq!(fc_weight(100.0), 0.0);
        assert_eq!(fc_weight(450.0), 90.0);
        assert_eq!(fc_weight(900.0), 210.0);
        assert_eq!(fc_weight(5000.0), 215.0);
    }

    #[test]
    fn pattern_escapes_family() {
        assert_eq!(pattern("Noto Sans", 500.0, false), "Noto Sans:weight=100");
        assert_eq!(pattern("Foo-Bar: Pro,X", 700.0, true), "Foo\\-Bar\\: Pro\\,X:weight=200:slant=100");
    }

    #[test]
    fn match_must_be_the_same_family() {
        let out = "/usr/share/fonts/noto/NotoSans-Medium.ttf\n0\nNoto Sans,Noto Sans Medium\n";
        assert_eq!(parse_match(out, "noto sans"), Some(("/usr/share/fonts/noto/NotoSans-Medium.ttf".into(), 0)));
        assert_eq!(parse_match("/f/NotoSans[wdth,wght].ttf\n327680\nNoto Sans\n", "Noto Sans"), Some(("/f/NotoSans[wdth,wght].ttf".into(), 0)));
        assert_eq!(parse_match("/f/DejaVuSans.ttf\n0\nDejaVu Sans\n", "Khong Co"), None, "fontconfig đưa font khác thay");
        assert_eq!(parse_match("", "Noto Sans"), None);
    }
}
