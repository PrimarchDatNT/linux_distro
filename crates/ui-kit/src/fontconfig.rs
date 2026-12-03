//! Tìm file font theo họ và độ đậm bằng `fc-match` của fontconfig, cùng cách app Qt và GTK tìm font,
//! nên ra đúng file mà các app đang dùng (kể cả luật riêng trong `~/.config/fontconfig`).
//! Máy không có `fc-match` (macOS) thì không tìm được, giao diện dùng font khác.
//!
//! Kết quả được nhớ trong `~/.cache/tre/fonts`: lúc vừa vào phiên, đĩa còn nguội, một lần `fc-match`
//! mất hơn một giây trên ổ cứng quay (fontconfig đọc bộ đệm của mọi thư mục font), mà compositor,
//! thanh bar, màn khoá đều cần font trước khi vẽ. Cài / gỡ font hay đổi luật chọn font thì thư mục
//! bộ đệm hoặc cấu hình của fontconfig đổi thời điểm sửa (xem `fontconfig_stamp`): hỏi lại `fc-match`.
//! File font đã nhớ mà không còn thì cũng hỏi lại.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// `fc-match` chậm hơn mức này (fontconfig đang dựng lại bộ đệm sau khi cài nhiều font) thì bỏ, để
/// màn khoá hay thanh bar không phải đợi.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// File font (đường dẫn, số thứ tự font trong file `.ttc`) của họ `family` ở độ đậm `weight` (thang
/// OpenType 100…900). `None` nếu không chạy được `fc-match` hoặc máy không có họ font đó (fontconfig
/// đưa một font khác ra thay).
pub fn find(family: &str, weight: f32, italic: bool) -> Option<(PathBuf, u32)> {
    let key = pattern(family, weight, italic);
    let file = platform::xdg::app_cache_dir().map(|d| d.join(CACHE_FILE));
    let cache = file.as_deref().and_then(Cache::read);
    if let Some(found) = cache.as_ref().and_then(|c| c.lookup(&fontconfig_stamp(), &key, Path::is_file)) {
        return found;
    }
    // Chạy không được, hoặc quá giờ (đĩa đang bận): không nhớ, lần sau hỏi lại.
    let found = run_fc_match(&key, family)?;
    if let Some(file) = &file {
        // Dấu lấy sau khi chạy: lần chạy này có thể vừa làm fontconfig ghi lại bộ đệm của nó.
        let mut cache = cache.unwrap_or_default();
        cache.insert(fontconfig_stamp(), key, found.clone());
        cache.write(file);
    }
    found
}

/// Chạy `fc-match` với mẫu `key`: `None` nếu không chạy được hoặc quá `TIMEOUT`, `Some(None)` nếu
/// máy không có họ `family`.
fn run_fc_match(key: &str, family: &str) -> Option<Option<(PathBuf, u32)>> {
    let mut child = Command::new("fc-match")
        .arg("--format=%{file}\n%{index}\n%{family}\n")
        .arg(key)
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
    Some(parse_match(&out, family))
}

/// Tên file bộ đệm trong `~/.cache/tre`.
const CACHE_FILE: &str = "fonts";

/// Dấu thay đổi của fontconfig: thời điểm sửa của các thư mục bộ đệm (cài / gỡ font thì `fc-cache`
/// ghi lại ở đó), của thư mục font riêng của người dùng (chép tay font vào mà chưa chạy `fc-cache`)
/// và của cấu hình (luật chọn font). Khác dấu đã lưu thì kết quả cũ không dùng nữa.
fn fontconfig_stamp() -> String {
    let mut paths = vec![PathBuf::from("/var/cache/fontconfig"), PathBuf::from("/etc/fonts/conf.d"), PathBuf::from("/etc/fonts/local.conf")];
    if let Some(cache) = platform::xdg::cache_home() {
        paths.push(cache.join("fontconfig"));
    }
    // Chỉ thư mục gốc: chép font vào thư mục con thì thời điểm sửa ở đây không đổi.
    if let Some(data) = platform::xdg::data_home() {
        paths.push(data.join("fonts"));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        paths.push(PathBuf::from(home).join(".fonts"));
    }
    if let Some(config) = platform::xdg::config_home() {
        paths.extend([config.join("fontconfig"), config.join("fontconfig/fonts.conf"), config.join("fontconfig/conf.d")]);
    }
    stamp_of(&paths, |p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Thời điểm sửa (nano giây) của từng đường dẫn, `-` nếu không có, cách nhau bằng dấu phẩy.
fn stamp_of(paths: &[PathBuf], mtime: impl Fn(&Path) -> Option<std::time::SystemTime>) -> String {
    let parts: Vec<String> = paths
        .iter()
        .map(|p| match mtime(p).and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
            Some(d) => d.as_nanos().to_string(),
            None => "-".into(),
        })
        .collect();
    parts.join(",")
}

/// Kết quả `fc-match` đã nhớ: mẫu tìm → file font (`None`: máy không có họ đó), cùng dấu fontconfig
/// lúc nhớ. File dạng dòng chữ: `stamp <dấu>`, rồi mỗi dòng `mẫu<TAB>file<TAB>số thứ tự`.
#[derive(Debug, Default, PartialEq)]
struct Cache {
    stamp: String,
    entries: HashMap<String, Option<(PathBuf, u32)>>,
}

impl Cache {
    fn read(path: &Path) -> Option<Self> {
        Some(Self::parse(&std::fs::read_to_string(path).ok()?))
    }

    fn parse(text: &str) -> Self {
        let mut cache = Self::default();
        for line in text.lines() {
            if let Some(stamp) = line.strip_prefix("stamp ") {
                cache.stamp = stamp.to_string();
                continue;
            }
            let mut cols = line.split('\t');
            let (Some(key), Some(file), Some(index)) = (cols.next(), cols.next(), cols.next()) else { continue };
            let Ok(index) = index.parse() else { continue };
            let found = (!file.is_empty()).then(|| (PathBuf::from(file), index));
            cache.entries.insert(key.to_string(), found);
        }
        cache
    }

    fn render(&self) -> String {
        let mut out = format!("# Kết quả fc-match của TRE (tự tạo lại nếu xoá)\nstamp {}\n", self.stamp);
        let mut keys: Vec<&String> = self.entries.keys().collect();
        keys.sort();
        for key in keys {
            let (file, index) = match &self.entries[key] {
                Some((file, index)) => (file.to_string_lossy().to_string(), *index),
                None => (String::new(), 0),
            };
            out += &format!("{key}\t{file}\t{index}\n");
        }
        out
    }

    /// Kết quả đã nhớ cho `key`, nếu còn dùng được: cùng dấu fontconfig, file font vẫn còn.
    fn lookup(&self, stamp: &str, key: &str, exists: impl Fn(&Path) -> bool) -> Option<Option<(PathBuf, u32)>> {
        if self.stamp != stamp {
            return None;
        }
        match self.entries.get(key)? {
            Some((file, index)) => exists(file).then(|| Some((file.clone(), *index))),
            None => Some(None),
        }
    }

    /// Nhớ thêm một kết quả; dấu fontconfig đã đổi thì bỏ các kết quả cũ.
    fn insert(&mut self, stamp: String, key: String, found: Option<(PathBuf, u32)>) {
        if self.stamp != stamp {
            self.entries.clear();
            self.stamp = stamp;
        }
        let printable = |s: &str| !s.contains(['\t', '\n']);
        if printable(&key) && found.as_ref().is_none_or(|(f, _)| printable(&f.to_string_lossy())) {
            self.entries.insert(key, found);
        }
    }

    /// Ghi ra file tạm rồi đổi tên: compositor, thanh bar, màn khoá có thể cùng ghi một lúc.
    fn write(&self, path: &Path) {
        let Some(dir) = path.parent() else { return };
        let tmp = dir.join(format!(".{CACHE_FILE}.{}", std::process::id()));
        let ok = std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, self.render()).is_ok();
        if !ok || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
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
    fn remembered_matches_are_used_until_fontconfig_changes() {
        let mut cache = Cache::default();
        let noto = Some((PathBuf::from("/f/NotoSans-Medium.ttf"), 0));
        cache.insert("s1".into(), "Noto Sans:weight=100".into(), noto.clone());
        cache.insert("s1".into(), "Khong Co:weight=80".into(), None);
        let back = Cache::parse(&cache.render());
        assert_eq!(back, cache, "ghi ra rồi đọc lại");
        let all = |_: &Path| true;
        assert_eq!(back.lookup("s1", "Noto Sans:weight=100", all), Some(noto.clone()));
        assert_eq!(back.lookup("s1", "Khong Co:weight=80", all), Some(None), "nhớ cả việc máy không có font");
        assert_eq!(back.lookup("s1", "Noto Sans:weight=200", all), None, "chưa hỏi lần nào");
        assert_eq!(back.lookup("s2", "Noto Sans:weight=100", all), None, "cài / gỡ font: hỏi lại");
        assert_eq!(back.lookup("s1", "Noto Sans:weight=100", |_| false), None, "file font đã bị gỡ");
        let mut changed = back;
        changed.insert("s2".into(), "Inter:weight=80".into(), None);
        assert_eq!(changed.entries.len(), 1, "dấu đổi: bỏ kết quả cũ");
        changed.insert("s2".into(), "Co\tTab".into(), None);
        assert_eq!(changed.entries.len(), 1, "không nhớ mẫu làm hỏng dòng");
    }

    #[test]
    fn stamp_lists_modification_times() {
        let paths = [PathBuf::from("/a"), PathBuf::from("/khong-co")];
        let t = UNIX_EPOCH + Duration::from_nanos(1_500);
        assert_eq!(stamp_of(&paths, |p| (p == Path::new("/a")).then_some(t)), "1500,-");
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
