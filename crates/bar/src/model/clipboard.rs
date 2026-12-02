//! Lịch sử clipboard (như Klipper của KDE): luật thuần, không Wayland, không file.
//!
//! - Mỗi lần app chép (Ctrl+C), bar đọc nội dung chính: chữ, hoặc ảnh PNG nếu không có chữ; kèm các
//!   định dạng phụ app đưa ra (HTML, danh sách tệp, JSON…, xem [`is_extra`]) để lúc dán lại từ lịch
//!   sử app nhận đủ như lần chép đầu (dán tệp vào Dolphin, chữ có định dạng). Nội dung từ trình
//!   quản lý mật khẩu (có kiểu `x-kde-passwordManagerHint`, như KeePassXC) không bao giờ lưu.
//! - Mới nhất đứng đầu, tối đa [`History::max`] mục (mặc định [`MAX_ITEMS`], đổi bằng
//!   `clipboard-history = N` trong file cấu hình); chép lại thứ đã có thì nó lên đầu, không thêm mới.
//!   Mục đã ghim (sao) không bị đẩy ra khi đầy, không bị "Clear history" xoá.
//! - Bar đặt lại một mục vào clipboard (chọn trong lịch sử, hoặc app vừa chép đã đóng) thì kèm kiểu
//!   [`OWN_MARK`], để lúc clipboard đổi bar biết đó là của chính nó.

use std::sync::Arc;

use ui_kit::Icon;

use crate::model::apps::fold;

/// Giữ chừng này mục nếu cấu hình không ghi khác (như Klipper).
pub const MAX_ITEMS: usize = 20;
/// Giới hạn số mục đặt được trong cấu hình (như Klipper).
pub const MAX_ITEMS_LIMIT: usize = 2048;
/// Chữ dài hơn chừng này byte thì không lưu vào lịch sử (vẫn dán được bình thường từ app chép).
pub const MAX_TEXT: usize = 512 * 1024;
/// Ảnh lớn hơn chừng này byte thì không lưu.
pub const MAX_IMAGE: usize = 24 * 1024 * 1024;
/// Mỗi định dạng phụ (HTML…) tối đa chừng này byte, mỗi mục tối đa chừng này định dạng phụ.
pub const MAX_FORMAT: usize = 1024 * 1024;
pub const MAX_FORMATS: usize = 12;

/// Kiểu chữ, theo thứ tự ưu tiên khi đọc; bar cũng đưa đủ các kiểu này khi đặt chữ vào clipboard.
pub const TEXT_MIMES: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"];
pub const IMAGE_MIME: &str = "image/png";
/// Danh sách tệp (chép tệp trong Dolphin).
pub const URI_LIST: &str = "text/uri-list";
/// Trình quản lý mật khẩu đánh dấu nội dung bí mật bằng kiểu này (quy ước của KDE).
pub const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";
/// Dấu của chính bar trên nội dung nó đặt vào clipboard.
pub const OWN_MARK: &str = "application/x-tre-clipboard";

/// Định dạng phụ giữ kèm một mục (như Klipper): mọi kiểu `text/*` khác chữ thường (HTML, danh sách
/// tệp, RTF…), JSON, XML, tên tệp gợi ý của KDE, danh sách tệp của GNOME.
pub fn is_extra(mime: &str) -> bool {
    (mime.starts_with("text/") && !mime.starts_with("text/plain"))
        || matches!(mime, "application/json" | "application/xml" | "application/x-kde-suggestedfilename" | "x-special/gnome-copied-files")
}

/// Nội dung chính của một mục: thứ hiện trong danh sách và dùng để tìm.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// Ảnh PNG nguyên bản, cỡ ảnh, và mã nhận dạng (băm nội dung) để đặt tên file.
    Image { png: Arc<[u8]>, width: u32, height: u32, id: u64 },
}

impl Content {
    fn same(&self, other: &Content) -> bool {
        match (self, other) {
            (Content::Text(a), Content::Text(b)) => a == b,
            (Content::Image { id: a, png: pa, .. }, Content::Image { id: b, png: pb, .. }) => a == b && pa.len() == pb.len(),
            _ => false,
        }
    }
}

/// Một định dạng phụ: kiểu và dữ liệu nguyên bản.
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub mime: String,
    pub data: Arc<[u8]>,
}

/// Đọc gì khi clipboard đổi: nội dung chính và các định dạng phụ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPlan {
    pub primary: Want,
    pub extras: Vec<String>,
}

/// Nội dung chính đọc theo kiểu nào.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Want {
    Text(&'static str),
    Image,
}

impl Want {
    pub fn mime(&self) -> &'static str {
        match self {
            Want::Text(m) => m,
            Want::Image => IMAGE_MIME,
        }
    }
}

/// Chọn kiểu để đọc trong các kiểu app đưa ra; `None`: không lưu (bí mật, của chính bar, hay
/// không có chữ, danh sách tệp hoặc ảnh PNG).
pub fn plan(mimes: &[String]) -> Option<ReadPlan> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    if has(PASSWORD_HINT) || has(OWN_MARK) {
        return None;
    }
    let primary = if let Some(m) = TEXT_MIMES.iter().find(|m| has(m)) {
        Want::Text(m)
    } else if has(URI_LIST) {
        Want::Text(URI_LIST)
    } else if has(IMAGE_MIME) {
        Want::Image
    } else {
        return None;
    };
    let mut extras: Vec<String> = Vec::new();
    for m in mimes {
        if is_extra(m) && !extras.contains(m) && extras.len() < MAX_FORMATS {
            extras.push(m.clone());
        }
    }
    Some(ReadPlan { primary, extras })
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
    /// Định dạng phụ trả lại kèm khi dán.
    pub formats: Vec<Format>,
    /// Đã ghim: không bị đẩy ra khi lịch sử đầy, không bị "Clear history" xoá.
    pub starred: bool,
    /// Ảnh nhỏ để hiện trong danh sách (chỉ mục ảnh).
    pub thumb: Option<Arc<Icon>>,
}

impl Entry {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: Content::Text(t.into()), formats: Vec::new(), starred: false, thumb: None }
    }

    /// Kèm định dạng phụ.
    pub fn with_format(mut self, mime: &str, data: &[u8]) -> Self {
        self.formats.push(Format { mime: mime.into(), data: Arc::from(data) });
        self
    }

    pub fn is_text(&self) -> bool {
        matches!(self.content, Content::Text(_))
    }

    /// Các kiểu bar đưa ra khi đặt mục này vào clipboard (kèm dấu của bar).
    pub fn mimes(&self) -> Vec<String> {
        let mut m: Vec<String> = match self.content {
            Content::Text(_) => TEXT_MIMES.iter().map(|s| s.to_string()).collect(),
            Content::Image { .. } => vec![IMAGE_MIME.to_string()],
        };
        for f in &self.formats {
            if !m.contains(&f.mime) {
                m.push(f.mime.clone());
            }
        }
        m.push(OWN_MARK.to_string());
        m
    }

    /// Dữ liệu trả cho app hỏi kiểu `mime`.
    pub fn bytes_for(&self, mime: &str) -> Option<Arc<[u8]>> {
        match &self.content {
            Content::Text(t) if TEXT_MIMES.contains(&mime) => return Some(Arc::from(t.as_bytes())),
            Content::Image { png, .. } if mime == IMAGE_MIME => return Some(png.clone()),
            _ => {}
        }
        if mime == OWN_MARK {
            return Some(Arc::from(&[][..]));
        }
        self.formats.iter().find(|f| f.mime == mime).map(|f| f.data.clone())
    }

    /// Bar đưa lại được mọi kiểu trong `offered` từ mục này: giữ clipboard thay app thì không mất gì.
    pub fn covers(&self, offered: &[String]) -> bool {
        offered.iter().all(|m| self.bytes_for(m).is_some())
    }

    /// Tệp đã chép (danh sách tệp kèm mục), đường dẫn đã giải mã.
    pub fn files(&self) -> Vec<String> {
        self.formats.iter().find(|f| f.mime == URI_LIST).map(|f| file_paths(&String::from_utf8_lossy(&f.data))).unwrap_or_default()
    }

    /// Dòng hiện trong danh sách: dòng đầu có chữ (gộp khoảng trắng), và dòng tiếp theo có chữ nếu
    /// có. Tệp đã chép: tên tệp (và số tệp còn lại), thư mục chứa.
    pub fn lines(&self) -> (String, Option<String>) {
        let files = self.files();
        if let Some(first) = files.first() {
            let (dir, name) = match first.rsplit_once('/') {
                Some((d, n)) if !n.is_empty() => (if d.is_empty() { "/" } else { d }, n),
                _ => ("", first.as_str()),
            };
            let name = match files.len() {
                1 => name.to_string(),
                n => format!("{name} and {} more", n - 1),
            };
            return (name, Some(dir.to_string()).filter(|d| !d.is_empty()));
        }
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

/// Chữ thay cho một danh sách tệp: đường dẫn các tệp, mỗi dòng một tệp (`None` nếu danh sách rỗng).
pub fn text_for_files(uri_list: &[u8]) -> Option<String> {
    let paths = file_paths(&String::from_utf8_lossy(uri_list));
    (!paths.is_empty()).then(|| paths.join("\n"))
}

/// Đường dẫn tệp trong một danh sách `text/uri-list`: các dòng `file://…`, giải mã `%xx`; dòng chú
/// thích (`#`) bỏ qua, địa chỉ khác `file://` giữ nguyên.
pub fn file_paths(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.strip_prefix("file://") {
            // `file:///home/…` (máy này) hoặc `file://localhost/home/…`.
            Some(rest) => percent_decode(rest.strip_prefix("localhost").unwrap_or(rest)),
            None => l.to_string(),
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Gộp khoảng trắng liền nhau (tab, nhiều dấu cách) thành một dấu cách; cắt bớt cho khỏi quá dài.
fn collapse(line: &str) -> String {
    line.split_whitespace().take(64).collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

/// Lịch sử, mới nhất đứng đầu.
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub items: Vec<Entry>,
    /// Số mục chưa ghim tối đa (mục đã ghim không tính).
    pub max: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { items: Vec::new(), max: MAX_ITEMS }
    }
}

impl History {
    /// Thêm một mục mới chép. Đã có thì đưa lên đầu (giữ ảnh nhỏ và dấu ghim đã có, định dạng phụ
    /// lấy theo lần chép mới). Trả về `true` nếu lịch sử đổi.
    pub fn push(&mut self, entry: Entry) -> bool {
        if let Some(i) = self.items.iter().position(|e| e.content.same(&entry.content)) {
            if i == 0 && (entry.formats.is_empty() || entry.formats == self.items[0].formats) {
                return false;
            }
            let old = self.items.remove(i);
            let formats = if entry.formats.is_empty() { old.formats } else { entry.formats };
            self.items.insert(0, Entry { formats, starred: old.starred || entry.starred, thumb: entry.thumb.or(old.thumb), ..entry });
            return true;
        }
        self.items.insert(0, entry);
        self.trim();
        true
    }

    /// Bỏ mục cũ nhất chưa ghim cho tới khi còn không quá [`History::max`] mục chưa ghim (mục đã
    /// ghim không tính vào giới hạn).
    fn trim(&mut self) {
        let max = self.max.max(1);
        while self.items.iter().filter(|e| !e.starred).count() > max {
            let Some(i) = self.items.iter().rposition(|e| !e.starred) else { break };
            self.items.remove(i);
        }
    }

    /// Đổi số mục tối đa (từ cấu hình), bỏ bớt mục cũ nếu đang nhiều hơn.
    pub fn set_max(&mut self, max: usize) {
        self.max = max.clamp(1, MAX_ITEMS_LIMIT);
        self.trim();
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

    /// "Clear history": xoá hết trừ mục đã ghim (như Klipper).
    pub fn clear(&mut self) {
        self.items.retain(|e| e.starred);
    }

    /// Ghim / bỏ ghim mục `i`.
    pub fn toggle_star(&mut self, i: usize) {
        if let Some(e) = self.items.get_mut(i) {
            e.starred = !e.starred;
        }
        self.trim();
    }

    /// Sửa chữ của mục `i` (như Klipper: chỉ còn chữ thường, bỏ định dạng phụ). Mục khác trùng chữ
    /// mới thì gộp vào (giữ dấu ghim). Trả về vị trí mới của mục.
    pub fn set_text(&mut self, i: usize, text: String) -> Option<usize> {
        self.items.get(i)?;
        let mut starred = self.items[i].starred;
        let content = Content::Text(text);
        let mut i = i;
        while let Some(j) = self.items.iter().enumerate().position(|(k, e)| k != i && e.content.same(&content)) {
            starred |= self.items[j].starred;
            self.items.remove(j);
            if j < i {
                i -= 1;
            }
        }
        self.items[i] = Entry { content, formats: Vec::new(), starred, thumb: None };
        Some(i)
    }

    /// Vị trí các mục khớp `query` (không phân biệt hoa thường và dấu: "tieng" khớp "Tiếng"; tệp
    /// khớp theo đường dẫn; mục ảnh khớp chữ "image"); `starred`: chỉ mục đã ghim.
    pub fn filter(&self, query: &str, starred: bool) -> Vec<usize> {
        let q = fold(query.trim());
        self.items
            .iter()
            .enumerate()
            .filter(|(_, e)| !starred || e.starred)
            .filter(|(_, e)| {
                q.is_empty()
                    || match &e.content {
                        Content::Text(t) => fold(t).contains(&q) || e.files().iter().any(|f| fold(f).contains(&q)),
                        Content::Image { .. } => "image".contains(q.as_str()),
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn any_starred(&self) -> bool {
        self.items.iter().any(|e| e.starred)
    }
}

/// Số mục tối đa ghi trong file cấu hình: dòng `clipboard-history = N` (1 tới
/// [`MAX_ITEMS_LIMIT`]). Không có hay sai thì `None`.
pub fn max_items_from_config(text: &str) -> Option<usize> {
    text.lines().filter_map(|raw| raw.split('#').next()?.split_once('=')).find_map(|(k, v)| {
        (k.trim() == "clipboard-history").then(|| v.trim().parse::<usize>().ok().filter(|n| (1..=MAX_ITEMS_LIMIT).contains(n)))?
    })
}

/// Mẫu cho ảnh xem trước.
pub fn sample() -> History {
    let size = 48u32;
    let rgba = (0..size * size).flat_map(|i| [0x3a + (i % size) as u8, 0x7c, 0xc7 - (i / size) as u8, 255]).collect();
    let thumb = Some(Arc::new(Icon { w: size, h: size, rgba }));
    let mut pinned = Entry::text("sudo pacman -Syu");
    pinned.starred = true;
    History {
        items: vec![
            Entry::text("git push origin main"),
            Entry::text("Xin chào, đây là một đoạn chữ tiếng Việt khá dài để xem danh sách cắt bớt chữ thế nào khi không đủ chỗ"),
            Entry { content: Content::Image { png: Arc::from(&[][..]), width: 1366, height: 768, id: 7 }, formats: Vec::new(), starred: false, thumb },
            Entry::text("/home/datnt/Pictures/tv.png\n/home/datnt/Pictures/tv2.png")
                .with_format(URI_LIST, b"file:///home/datnt/Pictures/tv.png\r\nfile:///home/datnt/Pictures/tv2.png\r\n"),
            Entry::text("fn main() {\n    println!(\"hello\");\n}"),
            Entry::text("https://github.com/PrimarchDatNT/linux_distro"),
            pinned,
        ],
        max: MAX_ITEMS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reads_text_first_with_extra_formats_and_skips_secrets_and_own_content() {
        let p = plan(&mimes(&["text/html", "text/plain", "UTF8_STRING", "application/x-qt-windows-mime;value=\"Rich Text Format\""])).unwrap();
        assert_eq!(p, ReadPlan { primary: Want::Text("text/plain"), extras: vec!["text/html".into()] });
        // Chép tệp trong Dolphin: chữ (đường dẫn) và danh sách tệp, kèm tên gợi ý.
        let dolphin = plan(&mimes(&["text/uri-list", "text/plain;charset=utf-8", "application/x-kde-suggestedfilename", "application/x-kde-cutselection"])).unwrap();
        assert_eq!(dolphin.primary, Want::Text("text/plain;charset=utf-8"));
        assert_eq!(dolphin.extras, ["text/uri-list", "application/x-kde-suggestedfilename"]);
        // Chép ảnh trong trình duyệt: ảnh và HTML.
        assert_eq!(plan(&mimes(&["image/png", "text/html"])), Some(ReadPlan { primary: Want::Image, extras: vec!["text/html".into()] }));
        assert_eq!(plan(&mimes(&["text/uri-list", "x-special/gnome-copied-files"])).unwrap().primary, Want::Text(URI_LIST));
        assert_eq!(plan(&mimes(&["text/plain", PASSWORD_HINT])), None, "mật khẩu không lưu");
        assert_eq!(plan(&mimes(&["text/plain", OWN_MARK])), None, "của chính bar");
        assert_eq!(plan(&mimes(&["application/x-qt-image"])), None);
        assert!(!is_extra("text/plain;charset=utf-16"), "cùng chữ, kiểu mã khác");
        assert_eq!(text_from_bytes(b"abc\0"), Some("abc".into()));
        assert_eq!(text_from_bytes(b"  \n\t"), None);
    }

    #[test]
    fn extra_formats_are_offered_back() {
        let e = Entry::text("/tmp/a b.txt").with_format(URI_LIST, b"file:///tmp/a%20b.txt\r\n").with_format("text/html", b"<b>x</b>");
        assert_eq!(e.mimes(), ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT", URI_LIST, "text/html", OWN_MARK]);
        assert_eq!(e.bytes_for(URI_LIST).as_deref(), Some(&b"file:///tmp/a%20b.txt\r\n"[..]));
        assert_eq!(e.bytes_for("text/plain").as_deref(), Some(&b"/tmp/a b.txt"[..]));
        assert_eq!(e.bytes_for("image/png"), None);
        assert_eq!(e.files(), ["/tmp/a b.txt"]);
        assert_eq!(e.lines(), ("a b.txt".to_string(), Some("/tmp".to_string())));
        let many = Entry::text("x").with_format(URI_LIST, "# chú thích\nfile:///home/d/%C3%A1nh.png\nfile://localhost/home/d/b.png\n".as_bytes());
        assert_eq!(many.files(), ["/home/d/ánh.png", "/home/d/b.png"]);
        assert_eq!(many.lines().0, "ánh.png and 1 more");
        assert_eq!(percent_decode("50%"), "50%", "%% thiếu số giữ nguyên");
        // Chữ thay cho danh sách tệp: đường dẫn, mỗi dòng một tệp; địa chỉ khác file:// giữ nguyên.
        assert_eq!(text_for_files(b"file:///home/d/a%20b.png\r\nhttps://x.org/c\r\n").as_deref(), Some("/home/d/a b.png\nhttps://x.org/c"));
        assert_eq!(text_for_files(b"# rong\r\n"), None);
        // Giữ clipboard thay app chỉ khi đưa lại được mọi kiểu của app.
        assert!(e.covers(&[URI_LIST.into(), "text/plain;charset=utf-8".into(), "text/html".into()]));
        assert!(!e.covers(&[URI_LIST.into(), "application/x-kde-cutselection".into()]), "dấu cắt tệp không giữ");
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
        // Chép lại cùng chữ mà có định dạng phụ mới: lấy định dạng mới.
        h.push(Entry::text("29").with_format("text/html", b"<i>29</i>"));
        assert_eq!(h.items[0].formats.len(), 1);
    }

    #[test]
    fn starred_items_survive_limits_and_clear() {
        let mut h = History { max: 3, ..Default::default() };
        h.push(Entry::text("ghim"));
        h.toggle_star(0);
        for i in 0..5 {
            h.push(Entry::text(format!("{i}")));
        }
        assert_eq!(h.items.iter().map(|e| e.lines().0).collect::<Vec<_>>(), ["4", "3", "2", "ghim"], "mục ghim không bị đẩy ra, không tính vào giới hạn");
        // Chép lại chữ của mục ghim: lên đầu, vẫn ghim.
        h.push(Entry::text("ghim"));
        assert!(h.items[0].starred);
        assert_eq!(h.filter("", true), [0]);
        h.clear();
        assert_eq!(h.items.len(), 1, "Clear giữ mục ghim");
        assert!(h.any_starred());
        h.set_max(1);
        h.push(Entry::text("mới"));
        assert_eq!(h.items.len(), 2, "ghim không tính vào giới hạn");
    }

    #[test]
    fn editing_text_drops_formats_and_merges_duplicates() {
        let mut h = History::default();
        h.push(Entry::text("b"));
        h.push(Entry::text("a").with_format("text/html", b"<b>a</b>"));
        h.toggle_star(1);
        // Sửa "a" thành "b": gộp với "b" có sẵn, giữ dấu ghim của nó.
        assert_eq!(h.set_text(0, "b".into()), Some(0));
        assert_eq!(h.items.len(), 1);
        assert!(h.items[0].starred && h.items[0].formats.is_empty());
        assert_eq!(h.set_text(5, "x".into()), None);
    }

    #[test]
    fn lines_search_and_config() {
        let e = Entry::text("\n\n   fn  main()\t{\n  body\n}");
        assert_eq!(e.lines(), ("fn main() {".to_string(), Some("body".to_string())));
        let h = sample();
        assert_eq!(h.filter("TIENG viet", false), vec![1]);
        assert_eq!(h.filter("imag", false), vec![2]);
        assert_eq!(h.filter("tv2", false), vec![3], "tệp khớp theo đường dẫn");
        assert_eq!(h.filter("", false).len(), h.items.len());
        assert_eq!(h.filter("", true), vec![6]);
        let img = &h.items[2];
        assert_eq!(img.lines(), ("Image".to_string(), Some("1366 × 768".to_string())));
        assert_eq!(img.mimes(), vec![IMAGE_MIME, OWN_MARK]);
        assert!(img.bytes_for("text/plain").is_none());
        assert_eq!(h.items[0].bytes_for("UTF8_STRING").as_deref(), Some(&b"git push origin main"[..]));
        assert_eq!(h.items[0].bytes_for(OWN_MARK).as_deref(), Some(&b""[..]));
        assert_eq!(max_items_from_config("scale = 1\nclipboard-history = 100  # nhiều hơn\n"), Some(100));
        assert_eq!(max_items_from_config("clipboard-history = 0"), None);
        assert_eq!(max_items_from_config("clipboard-history = nhiều"), None);
        assert_eq!(max_items_from_config("# clipboard-history = 5"), None);
    }
}
