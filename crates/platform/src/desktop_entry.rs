//! Luật chung của file `.desktop` (chuẩn freedesktop Desktop Entry), dùng cho menu ứng dụng của thanh
//! bar và cho app tự khởi động của compositor.

/// Tên desktop của phiên trong `XDG_CURRENT_DESKTOP`, dùng cho `OnlyShowIn` / `NotShowIn`.
pub const DESKTOP: &str = "linux-distro";

/// Tách danh sách cách nhau bằng `;` (`Categories=`, `OnlyShowIn=`…), bỏ phần rỗng.
pub fn split_list(value: &str) -> Vec<String> {
    value.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Lệnh để chạy qua `sh -c`: bỏ các mã `%f %u %i %c %k…` (mở app không kèm file), `%%` thành `%`,
/// gộp khoảng trắng.
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Các khoá quyết định app có hiện trong phiên này không: `OnlyShowIn`, `NotShowIn`, `TryExec`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShowRules {
    pub only_show_in: Option<Vec<String>>,
    pub not_show_in: Vec<String>,
    pub try_exec: Option<String>,
}

impl ShowRules {
    /// Ghi nhận một khoá của nhóm `[Desktop Entry]`; `false` nếu khoá không thuộc các luật này.
    pub fn take(&mut self, key: &str, value: &str) -> bool {
        match key {
            "OnlyShowIn" => self.only_show_in = Some(split_list(value)),
            "NotShowIn" => self.not_show_in = split_list(value),
            "TryExec" => self.try_exec = Some(value.to_string()),
            _ => return false,
        }
        true
    }

    /// App có hiện trong phiên `desktop` không. `exists`: chương trình của `TryExec` có trên máy không
    /// (chỉ gọi khi cần).
    pub fn allows(&self, desktop: &str, exists: impl Fn(&str) -> bool) -> bool {
        self.only_show_in.as_ref().is_none_or(|l| l.iter().any(|d| d == desktop))
            && !self.not_show_in.iter().any(|d| d == desktop)
            && self.try_exec.as_deref().is_none_or(exists)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_codes_are_dropped() {
        assert_eq!(strip_field_codes("app --open %U --pct 50%%"), "app --open --pct 50%");
        assert_eq!(strip_field_codes("  a   %f b "), "a b");
    }

    #[test]
    fn show_rules() {
        let rules = |pairs: &[(&str, &str)]| {
            let mut r = ShowRules::default();
            for (k, v) in pairs {
                assert!(r.take(k, v));
            }
            r
        };
        let has = |p: &str| p != "khong-co";
        assert!(rules(&[]).allows(DESKTOP, has));
        assert!(!rules(&[("OnlyShowIn", "KDE;")]).allows(DESKTOP, has));
        assert!(rules(&[("OnlyShowIn", "KDE;linux-distro;")]).allows(DESKTOP, has));
        assert!(!rules(&[("NotShowIn", "linux-distro")]).allows(DESKTOP, has));
        assert!(!rules(&[("TryExec", "khong-co")]).allows(DESKTOP, has));
        assert!(!ShowRules::default().take("Exec", "x"));
    }
}
