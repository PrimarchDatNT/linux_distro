//! Đọc file kiểu INI của freedesktop ("desktop entry" / "key file"): file `.desktop`, `kdeglobals`.
//!
//! Mỗi dòng (bỏ khoảng trắng hai đầu) là `[nhóm]`, `khoá=giá trị` hoặc `khoá[ngôn ngữ]=giá trị`.
//! Dòng chú thích (`#`), dòng trống và dòng không có `=` bị bỏ qua. Nhóm viết sai (thiếu `]`) coi như
//! nhóm không tên, để khoá trong đó không lẫn vào nhóm trước.

/// Một dòng `khoá=giá trị`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry<'a> {
    /// Nhóm chứa dòng này, không có ngoặc vuông (`Desktop Entry`, `General`).
    pub group: &'a str,
    pub key: &'a str,
    /// Ngôn ngữ của bản dịch (`vi` trong `Name[vi]=`), `None` nếu là bản gốc.
    pub locale: Option<&'a str>,
    pub value: &'a str,
}

/// Mọi dòng `khoá=giá trị` của `text`, theo thứ tự trong file.
pub fn entries(text: &str) -> impl Iterator<Item = Entry<'_>> {
    let mut group = "";
    text.lines().map(str::trim).filter_map(move |line| {
        if line.starts_with('[') {
            group = line.strip_prefix('[').and_then(|g| g.strip_suffix(']')).unwrap_or("");
            return None;
        }
        if line.starts_with('#') {
            return None;
        }
        let (k, value) = line.split_once('=')?;
        let k = k.trim();
        let (key, locale) = match k.split_once('[') {
            Some((key, rest)) => (key, Some(rest.trim_end_matches(']'))),
            None => (k, None),
        };
        Some(Entry { group, key, locale, value: value.trim() })
    })
}

/// Giá trị đầu tiên của `key` (bản gốc, không phải bản dịch) trong nhóm `group`.
pub fn get<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    entries(text).find(|e| e.group == group && e.key == key && e.locale.is_none()).map(|e| e.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_keys_and_locales() {
        let text = "# chú thích\n[Desktop Entry]\nName = Tệp \nName[vi]=Tệp tin\nrác\n[Desktop Action new]\nExec=x --new\n[hỏng\nExec=y\n";
        let all: Vec<Entry> = entries(text).collect();
        assert_eq!(all[0], Entry { group: "Desktop Entry", key: "Name", locale: None, value: "Tệp" });
        assert_eq!(all[1], Entry { group: "Desktop Entry", key: "Name", locale: Some("vi"), value: "Tệp tin" });
        assert_eq!(all[2], Entry { group: "Desktop Action new", key: "Exec", locale: None, value: "x --new" });
        assert_eq!(all[3].group, "", "nhóm viết sai không lẫn vào nhóm trước");
        assert_eq!(all.len(), 4, "dòng không có = bị bỏ");
        assert_eq!(get(text, "Desktop Action new", "Exec"), Some("x --new"));
        assert_eq!(get(text, "Desktop Entry", "Exec"), None);
    }
}
