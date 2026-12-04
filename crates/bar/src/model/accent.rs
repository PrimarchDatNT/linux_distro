//! Ô gõ mã màu ở trang Accent color: chỉ nhận chữ số hệ 16, tối đa 6 ký tự; dán thì lấy mã màu
//! trong chữ đã chép.

use ui_kit::palette;

/// Số chữ số tối đa của mã màu.
pub const MAX_DIGITS: usize = 6;

/// Thêm chữ vừa gõ vào ô: bỏ `#`, khoảng trắng và ký tự không phải chữ số hệ 16; viết thường.
/// Trả về `false` nếu không thêm được gì (phím không liên quan).
pub fn push(input: &mut String, typed: &str) -> bool {
    let before = input.len();
    for c in typed.chars().filter(char::is_ascii_hexdigit) {
        if input.len() >= MAX_DIGITS {
            break;
        }
        input.push(c.to_ascii_lowercase());
    }
    input.len() != before || typed.chars().any(|c| c == '#')
}

/// Mã màu trong chữ vừa dán (`#3daee9`, `3DAEE9`, `rgb: #3ae`…): 6 chữ số, `None` nếu không phải mã màu.
pub fn from_paste(text: &str) -> Option<String> {
    let text = text.trim();
    let code = text
        .rsplit(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or(text);
    palette::parse_hex(code).map(|c| palette::hex(c)[1..].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_only_hex_digits() {
        let mut s = String::new();
        assert!(push(&mut s, "#"), "# được nhận (không làm gì)");
        assert!(push(&mut s, "3D"));
        assert!(!push(&mut s, "g"));
        assert!(push(&mut s, "aee9ff"));
        assert_eq!(s, "3daee9");
        assert!(!push(&mut s, "1"), "đủ 6 chữ số");
    }

    #[test]
    fn pasting_finds_the_code() {
        assert_eq!(from_paste("#3DAEE9\n").as_deref(), Some("3daee9"));
        assert_eq!(from_paste("color: #3ae").as_deref(), Some("33aaee"));
        assert_eq!(from_paste("hello world"), None);
    }
}
