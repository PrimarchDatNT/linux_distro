//! Lịch sử clipboard (như Klipper của KDE): luật thuần, không Wayland, không file.
//!
//! - Mỗi lần app chép (Ctrl+C), bar đọc nội dung: chữ, hoặc ảnh PNG nếu không có chữ. Nội dung từ
//!   trình quản lý mật khẩu (có kiểu `x-kde-passwordManagerHint`, như KeePassXC) không bao giờ lưu.
//! - Mới nhất đứng đầu, tối đa [`MAX_ITEMS`] mục; chép lại thứ đã có thì nó lên đầu, không thêm mới.
//! - Bar đặt lại một mục vào clipboard (chọn trong lịch sử, hoặc app vừa chép đã đóng) thì kèm kiểu
//!   [`OWN_MARK`], để lúc clipboard đổi bar biết đó là của chính nó.

use std::sync::Arc;

use ui_kit::Icon;

use crate::model::apps::fold;

/// Giữ chừng này mục (như Klipper).
pub const MAX_ITEMS: usize = 20;
/// Chữ dài hơn chừng này byte thì không lưu vào lịch sử (vẫn dán được bình thường từ app chép).
pub const MAX_TEXT: usize = 512 * 1024;
/// Ảnh lớn hơn chừng này byte thì không lưu.
pub const MAX_IMAGE: usize = 24 * 1024 * 1024;

/// Kiểu chữ, theo thứ tự ưu tiên khi đọc; bar cũng đưa đủ các kiểu này khi đặt chữ vào clipboard.
pub const TEXT_MIMES: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"];
pub const IMAGE_MIME: &str = "image/png";
/// Danh sách tệp (chép tệp trong Dolphin): lưu như chữ.
pub const URI_LIST: &str = "text/uri-list";
/// Trình quản lý mật khẩu đánh dấu nội dung bí mật bằng kiểu này (quy ước của KDE).
pub const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";
/// Dấu của chính bar trên nội dung nó đặt vào clipboard.
pub const OWN_MARK: &str = "application/x-linux-distro-clipboard";

/// Nội dung một mục.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// Ảnh PNG nguyên bản, cỡ ảnh, và mã nhận dạng (băm nội dung) để đặt tên file.
    Image { png: Arc<[u8]>, width: u32, height: u32, id: u64 },
}

impl Content {
    /// Các kiểu bar đưa ra khi đặt nội dung này vào clipboard (kèm dấu của bar).
    pub fn mimes(&self) -> Vec<&'static str> {
        let mut m: Vec<&'static str> = match self {
            Content::Text(_) => TEXT_MIMES.to_vec(),
            Content::Image { .. } => vec![IMAGE_MIME],
        };
        m.push(OWN_MARK);
        m
    }

    /// Dữ liệu trả cho app hỏi kiểu `mime`.
    pub fn bytes_for(&self, mime: &str) -> Option<Arc<[u8]>> {
        match self {
            Content::Text(t) if TEXT_MIMES.contains(&mime) => Some(Arc::from(t.as_bytes())),
            Content::Image { png, .. } if mime == IMAGE_MIME => Some(png.clone()),
            _ if mime == OWN_MARK => Some(Arc::from(&[][..])),
            _ => None,
        }
    }

    fn same(&self, other: &Content) -> bool {
        match (self, other) {
            (Content::Text(a), Content::Text(b)) => a == b,
            (Content::Image { id: a, png: pa, .. }, Content::Image { id: b, png: pb, .. }) => a == b && pa.len() == pb.len(),
            _ => false,
        }
    }
}

/// Đọc nội dung mới trong clipboard theo kiểu nào.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Want {
    Text(&'static str),
    Image,
}

/// Chọn kiểu để đọc trong các kiểu app đưa ra; `None`: không lưu (bí mật, của chính bar, hay
/// không phải chữ hoặc ảnh PNG).
pub fn pick(mimes: &[String]) -> Option<Want> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    if has(PASSWORD_HINT) || has(OWN_MARK) {
        return None;
    }
    if let Some(m) = TEXT_MIMES.iter().find(|m| has(m)) {
        return Some(Want::Text(m));
    }
    if has(URI_LIST) {
        return Some(Want::Text(URI_LIST));
    }
    has(IMAGE_MIME).then_some(Want::Image)
}

/// Chữ đọc được: bỏ ký tự NUL ở cuối (vài app X11 thêm vào), chữ rỗng hay chỉ có khoảng trắng thì bỏ.
pub fn text_from_bytes(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string();
    (!text.trim().is_empty() && text.len() <= MAX_TEXT).then_some(text)
}

/// Một mục trong lịch sử.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub content: Content,
    /// Ảnh nhỏ để hiện trong danh sách (chỉ mục ảnh).
    pub thumb: Option<Arc<Icon>>,
}

impl Entry {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: Content::Text(t.into()), thumb: None }
    }

    /// Dòng hiện trong danh sách: dòng đầu có chữ (gộp khoảng trắng), và dòng tiếp theo có chữ nếu có.
    pub fn lines(&self) -> (String, Option<String>) {
        match &self.content {
            Content::Text(t) => {
                let mut lines = t.lines().map(collapse).filter(|l| !l.is_empty());
                let first = lines.next().unwrap_or_default();
                (first, lines.next())
            }
            Content::Image { width, height, .. } => ("Image".into(), Some(format!("{width} × {height}"))),
        }
    }
}

/// Gộp khoảng trắng liền nhau (tab, nhiều dấu cách) thành một dấu cách; cắt bớt cho khỏi quá dài.
fn collapse(line: &str) -> String {
    line.split_whitespace().take(64).collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

/// Lịch sử, mới nhất đứng đầu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub items: Vec<Entry>,
}

impl History {
    /// Thêm một mục mới chép. Đã có thì đưa lên đầu (giữ ảnh nhỏ đã có). Trả về `true` nếu lịch sử đổi.
    pub fn push(&mut self, entry: Entry) -> bool {
        if let Some(i) = self.items.iter().position(|e| e.content.same(&entry.content)) {
            if i == 0 {
                return false;
            }
            let old = self.items.remove(i);
            self.items.insert(0, Entry { thumb: entry.thumb.or(old.thumb), ..entry });
            return true;
        }
        self.items.insert(0, entry);
        self.items.truncate(MAX_ITEMS);
        true
    }

    /// Đưa mục `i` lên đầu (vừa chọn nó trong danh sách).
    pub fn promote(&mut self, i: usize) {
        if i < self.items.len() {
            let e = self.items.remove(i);
            self.items.insert(0, e);
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.items.len() {
            self.items.remove(i);
        }
    }

    /// Vị trí các mục khớp `query` (không phân biệt hoa thường và dấu: "tieng" khớp "Tiếng"); mục ảnh
    /// khớp chữ "image".
    pub fn filter(&self, query: &str) -> Vec<usize> {
        let q = fold(query.trim());
        self.items
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                q.is_empty()
                    || match &e.content {
                        Content::Text(t) => fold(t).contains(&q),
                        Content::Image { .. } => "image".contains(q.as_str()),
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// Mẫu cho ảnh xem trước.
pub fn sample() -> History {
    let size = 48u32;
    let rgba = (0..size * size).flat_map(|i| [0x3a + (i % size) as u8, 0x7c, 0xc7 - (i / size) as u8, 255]).collect();
    let thumb = Some(Arc::new(Icon { w: size, h: size, rgba }));
    History {
        items: vec![
            Entry::text("git push origin main"),
            Entry::text("Xin chào, đây là một đoạn chữ tiếng Việt khá dài để xem danh sách cắt bớt chữ thế nào khi không đủ chỗ"),
            Entry { content: Content::Image { png: Arc::from(&[][..]), width: 1366, height: 768, id: 7 }, thumb },
            Entry::text("fn main() {\n    println!(\"hello\");\n}"),
            Entry::text("https://github.com/PrimarchDatNT/linux_distro"),
            Entry::text("sudo pacman -Syu"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn picks_text_first_and_skips_secrets_and_own_content() {
        assert_eq!(pick(&mimes(&["text/html", "text/plain", "UTF8_STRING"])), Some(Want::Text("text/plain")));
        assert_eq!(pick(&mimes(&["image/png", "text/plain;charset=utf-8"])), Some(Want::Text("text/plain;charset=utf-8")));
        assert_eq!(pick(&mimes(&["image/png", "text/html"])), Some(Want::Image));
        assert_eq!(pick(&mimes(&["text/uri-list", "x-special/gnome-copied-files"])), Some(Want::Text(URI_LIST)));
        assert_eq!(pick(&mimes(&["text/plain", PASSWORD_HINT])), None, "mật khẩu không lưu");
        assert_eq!(pick(&mimes(&["text/plain", OWN_MARK])), None, "của chính bar");
        assert_eq!(pick(&mimes(&["application/x-qt-image"])), None);
        assert_eq!(text_from_bytes(b"abc\0"), Some("abc".into()));
        assert_eq!(text_from_bytes(b"  \n\t"), None);
    }

    #[test]
    fn history_moves_duplicates_to_top_and_keeps_a_limit() {
        let mut h = History::default();
        assert!(h.push(Entry::text("a")));
        assert!(h.push(Entry::text("b")));
        assert!(!h.push(Entry::text("b")), "chép lại mục đầu: không đổi");
        assert!(h.push(Entry::text("a")));
        assert_eq!(h.items.iter().map(|e| e.lines().0).collect::<Vec<_>>(), ["a", "b"]);
        for i in 0..30 {
            h.push(Entry::text(format!("{i}")));
        }
        assert_eq!(h.items.len(), MAX_ITEMS);
        assert_eq!(h.items[0].lines().0, "29");
        h.promote(3);
        assert_eq!(h.items[0].lines().0, "26");
        h.remove(0);
        assert_eq!(h.items[0].lines().0, "29");
        h.remove(99);
        assert_eq!(h.items.len(), MAX_ITEMS - 1);
    }

    #[test]
    fn lines_and_search() {
        let e = Entry::text("\n\n   fn  main()\t{\n  body\n}");
        assert_eq!(e.lines(), ("fn main() {".to_string(), Some("body".to_string())));
        let h = sample();
        assert_eq!(h.filter("TIENG viet"), vec![1]);
        assert_eq!(h.filter("imag"), vec![2]);
        assert_eq!(h.filter("").len(), h.items.len());
        let img = &h.items[2];
        assert_eq!(img.lines(), ("Image".to_string(), Some("1366 × 768".to_string())));
        assert_eq!(img.content.mimes(), vec![IMAGE_MIME, OWN_MARK]);
        assert!(img.content.bytes_for("text/plain").is_none());
        assert_eq!(h.items[0].content.bytes_for("UTF8_STRING").as_deref(), Some(&b"git push origin main"[..]));
        assert_eq!(h.items[0].content.bytes_for(OWN_MARK).as_deref(), Some(&b""[..]));
    }
}
