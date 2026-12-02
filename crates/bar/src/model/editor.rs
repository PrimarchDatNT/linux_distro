//! Ô sửa chữ nhiều dòng của trang Clipboard (sửa một mục, như trang Edit của Klipper): con trỏ,
//! gõ, xoá, đi theo ký tự / dòng, và ngắt dòng theo bề rộng khung. Không phụ thuộc cách vẽ: bề
//! rộng chữ do người gọi đo.

use std::collections::HashMap;

/// Chữ dài hơn chừng này byte thì không sửa trong bảng (ngắt dòng, vẽ lại mỗi phím sẽ chậm).
pub const MAX_EDIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    /// Mục đang sửa (vị trí trong lịch sử).
    pub index: usize,
    pub text: String,
    /// Vị trí con trỏ: byte, luôn ở ranh giới ký tự.
    pub cursor: usize,
}

impl Editor {
    /// Sửa `text`, con trỏ ở cuối.
    pub fn new(index: usize, text: String) -> Self {
        let cursor = text.len();
        Self { index, text, cursor }
    }

    pub fn insert(&mut self, s: &str) {
        if self.text.len() + s.len() > MAX_EDIT {
            return;
        }
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    fn prev(&self) -> Option<usize> {
        self.text[..self.cursor].char_indices().next_back().map(|(i, _)| i)
    }

    fn next(&self) -> Option<usize> {
        self.text[self.cursor..].chars().next().map(|c| self.cursor + c.len_utf8())
    }

    pub fn backspace(&mut self) {
        if let Some(p) = self.prev() {
            self.text.replace_range(p..self.cursor, "");
            self.cursor = p;
        }
    }

    pub fn delete(&mut self) {
        if let Some(n) = self.next() {
            self.text.replace_range(self.cursor..n, "");
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.prev().unwrap_or(0);
    }

    pub fn right(&mut self) {
        self.cursor = self.next().unwrap_or(self.text.len());
    }

    /// Đầu / cuối dòng (dòng thật, giữa hai dấu xuống dòng).
    pub fn home(&mut self) {
        self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
    }

    pub fn end(&mut self) {
        self.cursor = self.text[self.cursor..].find('\n').map_or(self.text.len(), |i| self.cursor + i);
    }

    /// Lên / xuống `delta` dòng hiện trên màn hình (`lines`: kết quả của [`wrap`]), giữ cột (số ký tự
    /// tính từ đầu dòng) nếu được.
    pub fn vertical(&mut self, lines: &[(usize, usize)], delta: i32) {
        let current = line_of(lines, self.cursor);
        let (start, _) = lines[current];
        let column = self.text[start..self.cursor].chars().count();
        let target = (current as i64 + delta as i64).clamp(0, lines.len() as i64 - 1) as usize;
        if target == current {
            self.cursor = if delta < 0 { 0 } else { self.text.len() };
            return;
        }
        let (s, e) = lines[target];
        self.cursor = self.text[s..e].char_indices().nth(column).map_or(e, |(i, _)| s + i);
    }
}

/// Dòng (trong kết quả của [`wrap`]) chứa vị trí `cursor`. Con trỏ ở chỗ ngắt mềm thì tính là đầu
/// dòng sau.
pub fn line_of(lines: &[(usize, usize)], cursor: usize) -> usize {
    lines.iter().rposition(|&(s, _)| s <= cursor).unwrap_or(0)
}

/// Ngắt `text` thành các dòng hiện vừa bề rộng `max`: mỗi dòng là khoảng byte (đầu, cuối), không
/// gồm dấu xuống dòng. Dòng dài ngắt sau dấu cách gần nhất, không có thì ngắt giữa từ. `width`: bề
/// rộng một ký tự (gọi một lần cho mỗi ký tự khác nhau).
pub fn wrap(text: &str, max: f32, mut width: impl FnMut(char) -> f32) -> Vec<(usize, usize)> {
    let mut cache: HashMap<char, f32> = HashMap::new();
    let mut w = |c: char| *cache.entry(c).or_insert_with(|| width(c));
    let mut lines = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let mut ls = start;
        let mut x = 0.0;
        // Chỗ ngắt được gần nhất: ngay sau một dấu cách.
        let mut brk: Option<usize> = None;
        for (i, c) in line.char_indices() {
            let pos = start + i;
            let cw = w(c);
            if x + cw > max && pos > ls {
                let cut = brk.filter(|&b| b > ls).unwrap_or(pos);
                lines.push((ls, cut));
                ls = cut;
                x = text[ls..pos].chars().map(&mut w).sum();
                brk = None;
            }
            x += cw;
            if c == ' ' {
                brk = Some(pos + 1);
            }
        }
        lines.push((ls, end));
        start = end + 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_deleting() {
        let mut e = Editor::new(3, "xin chà".into());
        e.insert("o");
        assert_eq!(e.text, "xin chào");
        e.left();
        e.left();
        e.backspace();
        assert_eq!((e.text.as_str(), e.cursor), ("xin cào", 5));
        e.delete();
        assert_eq!(e.text, "xin co");
        e.home();
        e.insert("> ");
        assert_eq!(e.text, "> xin co");
        e.end();
        e.insert("\nhai");
        e.home();
        assert_eq!(e.cursor, "> xin co\n".len());
        e.right();
        e.right();
        e.right();
        e.right();
        assert_eq!(e.cursor, e.text.len(), "không qua cuối");
        e.backspace();
        e.backspace();
        e.backspace();
        e.backspace();
        assert_eq!(e.text, "> xin co");
    }

    #[test]
    fn wraps_at_spaces_and_newlines() {
        // Mỗi ký tự rộng 1: khung rộng 6.
        let lines = wrap("một hai ba\n\nbốn", 6.0, |_| 1.0);
        let text = "một hai ba\n\nbốn";
        let shown: Vec<&str> = lines.iter().map(|&(s, e)| &text[s..e]).collect();
        assert_eq!(shown, ["một ", "hai ba", "", "bốn"]);
        // Từ dài hơn khung: ngắt giữa từ.
        let long = "abcdefghij";
        let shown: Vec<&str> = wrap(long, 4.0, |_| 1.0).iter().map(|&(s, e)| &long[s..e]).collect();
        assert_eq!(shown, ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4.0, |_| 1.0), [(0, 0)]);
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let text = "abcdef\nxy\nlonger line";
        let lines = wrap(text, 100.0, |_| 1.0);
        let mut e = Editor::new(0, text.into());
        e.cursor = 4; // sau "abcd"
        e.vertical(&lines, 1);
        assert_eq!(e.cursor, 9, "dòng ngắn: về cuối dòng");
        e.vertical(&lines, 1);
        assert_eq!(&text[e.cursor..], "nger line", "cột 2 của dòng dưới");
        e.vertical(&lines, 1);
        assert_eq!(e.cursor, text.len(), "dòng cuối: xuống nữa thì về cuối chữ");
        e.vertical(&lines, -5);
        assert_eq!(e.cursor, 6, "lên dòng đầu, cột 11 không có: cuối dòng");
        e.vertical(&lines, -1);
        assert_eq!(e.cursor, 0, "đã ở dòng đầu: lên nữa thì về đầu chữ");
        assert_eq!(line_of(&lines, 7), 1);
    }
}
