//! Lịch sử clipboard ngoài bộ nhớ: lưu xuống đĩa để còn sau khi đăng nhập lại (như Klipper), và
//! đọc / ghi nội dung clipboard qua pipe (app gửi dữ liệu qua một đầu pipe, chậm hay treo cũng không
//! được làm treo thanh bar: mọi việc ở luồng riêng, có giới hạn thời gian và dung lượng).
//!
//! Lưu ở `~/.local/state/tre/clipboard/`: `history.json` (danh sách, mới nhất trước, kèm dấu ghim),
//! mỗi ảnh một file `<mã>.png`, mỗi định dạng phụ (HTML, danh sách tệp…) một file `<mã>.dat`. Thư mục
//! chỉ chủ máy đọc được (0700): clipboard hay có thứ riêng tư.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::model::clipboard::{Content, Entry, Format, MAX_FORMAT, MAX_IMAGE, MAX_ITEMS_LIMIT, MAX_TEXT, URI_LIST, Want, text_for_files, text_from_bytes};

/// Cỡ ảnh nhỏ trong danh sách (pixel thật, đủ nét ở tỉ lệ 2).
const THUMB: u32 = 96;
/// App phải gửi xong dữ liệu trong chừng này.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// App phải đọc xong dữ liệu bar gửi trong chừng này.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn dir() -> Option<PathBuf> {
    platform::xdg::app_state_dir().map(|d| d.join("clipboard"))
}

/// Mã của một ảnh: băm nội dung.
pub fn image_id(png: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    png.hash(&mut h);
    h.finish()
}

/// Mục ảnh từ dữ liệu PNG: đọc cỡ ảnh, làm ảnh nhỏ. Không phải PNG đọc được thì `None`.
pub fn image_entry(png: Arc<[u8]>) -> Option<Entry> {
    if png.len() > MAX_IMAGE || !png.starts_with(b"\x89PNG") {
        return None;
    }
    let full = crate::services::art::decode(&png)?;
    let (width, height) = (full.w, full.h);
    let thumb = crate::services::art::cover(&full, THUMB);
    let id = image_id(&png);
    Some(Entry { content: Content::Image { png, width, height, id }, formats: Vec::new(), starred: false, thumb: Some(Arc::new(thumb)) })
}

/// Mục từ dữ liệu đọc được theo kiểu `want`.
pub fn entry_from(want: &Want, bytes: Vec<u8>) -> Option<Entry> {
    match want {
        Want::Text(_) => text_from_bytes(&bytes).map(Entry::text),
        Want::Image => image_entry(Arc::from(bytes)),
    }
}

/// Một lần chép đã đọc.
pub struct Copied {
    pub entry: Entry,
    /// App đưa ra kiểu chữ nhưng gửi về rỗng, chữ lấy từ danh sách tệp. KSystemClipboard của KDE làm
    /// vậy với nội dung chỉ có URL (như nút "Copy to Clipboard" của Spectacle sau khi lưu ảnh): nó
    /// thêm `text/plain;charset=utf-8` vào các kiểu đưa ra nhưng không có chữ để gửi.
    pub text_from_files: bool,
}

/// Đọc một lần chép: nội dung chính từ `primary`, rồi lần lượt các định dạng phụ (đọc không được hay
/// lớn quá thì bỏ định dạng đó). Chữ rỗng mà có danh sách tệp thì chữ là đường dẫn các tệp; còn lại,
/// nội dung chính không dùng được thì `None`.
pub fn read_entry(primary: (Want, OwnedFd), extras: Vec<(String, OwnedFd)>) -> Option<Copied> {
    let (want, fd) = primary;
    let main = read_all(fd, limit_for(&want)).and_then(|bytes| entry_from(&want, bytes));
    let mut formats = Vec::new();
    for (mime, fd) in extras {
        // Vẫn đọc hết các pipe dù nội dung chính hỏng, để app không chờ ghi mãi.
        let Some(data) = read_all(fd, MAX_FORMAT).filter(|d| !d.is_empty()) else { continue };
        formats.push(Format { mime, data: Arc::from(data) });
    }
    let (mut entry, text_from_files) = match main {
        Some(entry) => (entry, false),
        None if matches!(want, Want::Text(m) if m != URI_LIST) => {
            let list = formats.iter().find(|f| f.mime == URI_LIST)?;
            (Entry::text(text_for_files(&list.data)?), true)
        }
        None => return None,
    };
    entry.formats.extend(formats);
    Some(Copied { entry, text_from_files })
}

/// Mã PNG xám của mã QR, mỗi ô `px` × `px` điểm ảnh (chép mã QR ra dạng ảnh).
pub fn qr_png(qr: &crate::model::qr::Qr, px: usize) -> Vec<u8> {
    let (side, pixels) = qr.gray(px);
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, side as u32, side as u32);
    e.set_color(png::ColorType::Grayscale);
    if let Ok(mut w) = e.write_header() {
        let _ = w.write_image_data(&pixels);
    }
    out
}

/// Chờ `fd` đọc / ghi được tối đa tới `deadline`.
fn wait(fd: &OwnedFd, events: libc::c_short, deadline: Instant) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events, revents: 0 };
    // An toàn: một pollfd hợp lệ, fd còn mở suốt lời gọi.
    let n = unsafe { libc::poll(&mut p, 1, left.as_millis().min(i32::MAX as u128) as libc::c_int) };
    n > 0 && p.revents & (events | libc::POLLHUP) != 0
}

fn set_nonblocking(fd: &OwnedFd) {
    // An toàn: fd còn mở; chỉ đổi cờ trạng thái.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// Đọc hết đầu đọc của pipe (tới khi app đóng đầu ghi). Quá `limit` byte hay quá giờ thì `None`.
pub fn read_all(fd: OwnedFd, limit: usize) -> Option<Vec<u8>> {
    set_nonblocking(&fd);
    let deadline = Instant::now() + READ_TIMEOUT;
    let probe = fd.try_clone().ok()?;
    let mut file = std::fs::File::from(fd);
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Some(out),
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                if out.len() > limit {
                    return None;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if !wait(&probe, libc::POLLIN, deadline) {
                    return None;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// Ghi `data` vào đầu ghi của pipe app đưa, rồi đóng. App không đọc thì bỏ sau một lúc.
pub fn write_all(fd: OwnedFd, data: &[u8]) {
    set_nonblocking(&fd);
    let deadline = Instant::now() + WRITE_TIMEOUT;
    let Ok(probe) = fd.try_clone() else { return };
    let mut file = std::fs::File::from(fd);
    let mut rest = data;
    while !rest.is_empty() {
        match file.write(rest) {
            Ok(0) => return,
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if !wait(&probe, libc::POLLOUT, deadline) {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // App đã đóng đầu đọc (EPIPE) hay lỗi khác: thôi.
            Err(_) => return,
        }
    }
}

/// Dung lượng tối đa khi đọc theo kiểu `want`.
pub fn limit_for(want: &Want) -> usize {
    match want {
        Want::Text(_) => MAX_TEXT,
        Want::Image => MAX_IMAGE,
    }
}

/// Tên file hợp lệ trong thư mục lịch sử: không có "/" hay "..", phòng file bị sửa tay.
fn safe_name(file: &str) -> bool {
    !file.is_empty() && !file.contains('/') && !file.starts_with('.')
}

/// Đọc lịch sử đã lưu (ảnh nhỏ được làm lại từ file ảnh). File hỏng thì coi như trống; mục nào hỏng
/// thì bỏ mục đó.
pub fn load_from(dir: &Path) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(dir.join("history.json")) else { return Vec::new() };
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut out = Vec::new();
    for item in list.iter().take(MAX_ITEMS_LIMIT) {
        let entry = if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
            text_from_bytes(t.as_bytes()).map(Entry::text)
        } else if let Some(file) = item.get("image").and_then(|f| f.as_str()).filter(|f| safe_name(f)) {
            std::fs::read(dir.join(file)).ok().and_then(|b| image_entry(Arc::from(b)))
        } else {
            None
        };
        let Some(mut entry) = entry else { continue };
        entry.starred = item.get("starred").and_then(|s| s.as_bool()).unwrap_or(false);
        for f in item.get("formats").and_then(|f| f.as_array()).into_iter().flatten() {
            let (Some(mime), Some(file)) = (f.get("mime").and_then(|m| m.as_str()), f.get("file").and_then(|m| m.as_str())) else { continue };
            if !safe_name(file) {
                continue;
            }
            if let Some(data) = std::fs::read(dir.join(file)).ok().filter(|d| d.len() <= MAX_FORMAT) {
                entry.formats.push(Format { mime: mime.into(), data: Arc::from(data) });
            }
        }
        out.push(entry);
    }
    out
}

/// Tên file của một định dạng phụ: băm kiểu và dữ liệu.
fn format_file(f: &Format) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.mime.hash(&mut h);
    f.data.hash(&mut h);
    format!("{:016x}.dat", h.finish())
}

/// Ghi lịch sử: ảnh, định dạng phụ mới thành file, danh sách ghi ra file tạm rồi đổi tên (không bao
/// giờ để lại file dở), xoá file không còn trong lịch sử.
pub fn save_to(dir: &Path, items: &[Entry]) -> std::io::Result<()> {
    create_private_dir(dir)?;
    let mut keep = HashSet::new();
    let mut list = Vec::new();
    for e in items {
        let mut item = match &e.content {
            Content::Text(t) => serde_json::json!({ "text": t }),
            Content::Image { png, width, height, id } => {
                let file = format!("{id:016x}.png");
                let path = dir.join(&file);
                if !path.exists() {
                    write_private(&path, png)?;
                }
                keep.insert(file.clone());
                serde_json::json!({ "image": file, "width": width, "height": height })
            }
        };
        if e.starred {
            item["starred"] = serde_json::json!(true);
        }
        if !e.formats.is_empty() {
            let mut formats = Vec::new();
            for f in &e.formats {
                let file = format_file(f);
                let path = dir.join(&file);
                if !path.exists() {
                    write_private(&path, &f.data)?;
                }
                formats.push(serde_json::json!({ "mime": f.mime, "file": file }));
                keep.insert(file);
            }
            item["formats"] = serde_json::Value::Array(formats);
        }
        list.push(item);
    }
    let tmp = dir.join("history.json.tmp");
    write_private(&tmp, serde_json::Value::Array(list).to_string().as_bytes())?;
    std::fs::rename(&tmp, dir.join("history.json"))?;
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if (name.ends_with(".png") || name.ends_with(".dat")) && !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(())
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(data)
}

/// Luồng ghi lịch sử: nhận ảnh chụp lịch sử, chỉ ghi bản mới nhất (gửi dồn dập thì gộp lại).
pub struct Store {
    tx: std::sync::mpsc::Sender<Vec<Entry>>,
}

impl Store {
    /// Mở luồng: đọc lịch sử đã lưu rồi gọi `loaded` (ở luồng đó), sau đó chờ lệnh ghi.
    pub fn spawn(loaded: impl FnOnce(Vec<Entry>) + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<Entry>>();
        let spawned = std::thread::Builder::new().name("clipboard-store".into()).spawn(move || {
            let Some(dir) = dir() else { return };
            loaded(load_from(&dir));
            while let Ok(mut latest) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    latest = newer;
                }
                if let Err(e) = save_to(&dir, &latest) {
                    eprintln!("Không lưu được lịch sử clipboard vào {}: {e}", dir.display());
                }
            }
        });
        if let Err(e) = spawned {
            eprintln!("Không mở được luồng lưu lịch sử clipboard: {e}");
        }
        Self { tx }
    }

    /// Ghi ở luồng riêng (dữ liệu dùng chung qua `Arc`, chép rẻ; ảnh nhỏ không ghi).
    pub fn save(&self, items: &[Entry]) {
        let _ = self.tx.send(items.iter().map(|e| Entry { thumb: None, ..e.clone() }).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, 2, 1);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
        out
    }

    #[test]
    fn saves_and_loads_text_and_images_privately() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("clip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = image_entry(Arc::from(png_bytes())).expect("đọc được PNG");
        let Content::Image { width, height, id, .. } = img.content else { panic!() };
        assert_eq!((width, height), (2, 1));
        let mut files = Entry::text("/tmp/a").with_format("text/uri-list", b"file:///tmp/a\r\n").with_format("text/html", b"<b>a</b>");
        files.starred = true;
        let items = vec![Entry::text("dòng 1\ndòng 2 \"ngoặc\""), img.clone(), Entry::text("b"), files.clone()];
        save_to(&dir, &items).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let json = dir.join("history.json");
        assert_eq!(std::fs::metadata(&json).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(dir.join(format!("{id:016x}.png")).exists());
        let loaded = load_from(&dir);
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded[0].content, items[0].content);
        assert_eq!(loaded[1].content, items[1].content);
        assert!(loaded[1].thumb.is_some());
        assert_eq!(loaded[3], files, "định dạng phụ và dấu ghim");
        let dat = format_file(&files.formats[0]);
        assert_eq!(std::fs::metadata(dir.join(&dat)).unwrap().permissions().mode() & 0o777, 0o600);
        // Bỏ ảnh và mục có định dạng phụ khỏi lịch sử: file của chúng bị xoá.
        save_to(&dir, &[Entry::text("b")]).unwrap();
        assert!(!dir.join(format!("{id:016x}.png")).exists());
        assert!(!dir.join(&dat).exists());
        assert_eq!(load_from(&dir).len(), 1);
        // File hỏng hay đường dẫn lạ: bỏ qua.
        std::fs::write(&json, r#"[{"image":"../../etc/passwd"},{"text":"ok","formats":[{"mime":"text/html","file":"../x"}]}]"#).unwrap();
        assert_eq!(load_from(&dir).iter().map(|e| e.lines().0).collect::<Vec<_>>(), ["ok"]);
        std::fs::write(&json, "rác").unwrap();
        assert!(load_from(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pipes_with_limits() {
        let (r, w) = std::io::pipe().unwrap();
        let writer = std::thread::spawn(move || write_all(OwnedFd::from(w), &vec![7u8; 300_000]));
        let got = read_all(OwnedFd::from(r), 1_000_000).expect("đọc được");
        writer.join().unwrap();
        assert_eq!(got.len(), 300_000);
        // Quá giới hạn thì bỏ.
        let (r, w) = std::io::pipe().unwrap();
        let writer = std::thread::spawn(move || write_all(OwnedFd::from(w), &vec![1u8; 200_000]));
        assert_eq!(read_all(OwnedFd::from(r), 100_000), None);
        writer.join().unwrap();
        assert_eq!(entry_from(&Want::Text("text/plain"), b"xin chao".to_vec()).map(|e| e.lines().0), Some("xin chao".into()));
        assert_eq!(entry_from(&Want::Image, b"not png".to_vec()), None);
        // Một lần chép: chữ kèm HTML.
        let pipe = |data: &'static [u8]| {
            let (r, w) = std::io::pipe().unwrap();
            std::thread::spawn(move || write_all(OwnedFd::from(w), data));
            OwnedFd::from(r)
        };
        let c = read_entry((Want::Text("text/plain"), pipe(b"x")), vec![("text/html".into(), pipe(b"<b>x</b>")), ("text/rtf".into(), pipe(b""))]).unwrap();
        assert!(!c.text_from_files);
        assert_eq!(c.entry.formats.len(), 1, "định dạng rỗng bị bỏ");
        assert_eq!(c.entry.bytes_for("text/html").as_deref(), Some(&b"<b>x</b>"[..]));
        assert!(read_entry((Want::Text("text/plain"), pipe(b"  ")), vec![("text/html".into(), pipe(b"<i></i>"))]).is_none());
        // Như nút "Copy to Clipboard" của Spectacle: chữ rỗng, có danh sách tệp → chữ là đường dẫn.
        let shot = b"file:///home/me/Pictures/Screenshot%20a.png\r\n";
        let c = read_entry((Want::Text("text/plain;charset=utf-8"), pipe(b"")), vec![("text/uri-list".into(), pipe(shot))]).unwrap();
        assert!(c.text_from_files);
        assert_eq!(c.entry.content, Content::Text("/home/me/Pictures/Screenshot a.png".into()));
        assert_eq!(c.entry.bytes_for("text/uri-list").as_deref(), Some(&shot[..]), "giữ danh sách tệp để dán ra tệp");
        assert!(c.entry.covers(&["text/uri-list".into(), "text/plain;charset=utf-8".into()]));
        assert!(read_entry((Want::Text("text/plain"), pipe(b"")), vec![("text/uri-list".into(), pipe(b"# comment only\r\n"))]).is_none());
    }

    #[test]
    fn qr_as_png() {
        let qr = crate::model::qr::Qr::encode("xin chào").unwrap();
        let png = qr_png(&qr, 4);
        let e = image_entry(Arc::from(png)).expect("PNG hợp lệ");
        let Content::Image { width, .. } = e.content else { panic!() };
        assert_eq!(width as usize, qr.full_size() * 4);
    }
}
