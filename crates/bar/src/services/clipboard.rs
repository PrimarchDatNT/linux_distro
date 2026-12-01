//! Lịch sử clipboard ngoài bộ nhớ: lưu xuống đĩa để còn sau khi đăng nhập lại (như Klipper), và
//! đọc / ghi nội dung clipboard qua pipe (app gửi dữ liệu qua một đầu pipe, chậm hay treo cũng không
//! được làm treo thanh bar: mọi việc ở luồng riêng, có giới hạn thời gian và dung lượng).
//!
//! Lưu ở `~/.local/state/linux-distro/clipboard/`: `history.json` (danh sách, mới nhất trước) và
//! mỗi ảnh một file `<mã>.png`. Thư mục chỉ chủ máy đọc được (0700): clipboard hay có thứ riêng tư.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::model::clipboard::{Content, Entry, MAX_IMAGE, MAX_ITEMS, MAX_TEXT, Want, text_from_bytes};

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
    Some(Entry { content: Content::Image { png, width, height, id }, thumb: Some(Arc::new(thumb)) })
}

/// Mục từ dữ liệu đọc được theo kiểu `want`.
pub fn entry_from(want: &Want, bytes: Vec<u8>) -> Option<Entry> {
    match want {
        Want::Text(_) => text_from_bytes(&bytes).map(Entry::text),
        Want::Image => image_entry(Arc::from(bytes)),
    }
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

/// Đọc lịch sử đã lưu (ảnh nhỏ được làm lại từ file ảnh). File hỏng thì coi như trống.
pub fn load_from(dir: &Path) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(dir.join("history.json")) else { return Vec::new() };
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut out = Vec::new();
    for item in list.iter().take(MAX_ITEMS) {
        if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
            if let Some(t) = text_from_bytes(t.as_bytes()) {
                out.push(Entry::text(t));
            }
        } else if let Some(file) = item.get("image").and_then(|f| f.as_str()) {
            // Chỉ tên file trong thư mục này (không có "/" hay ".."), phòng file bị sửa tay.
            if file.contains('/') || file.starts_with('.') {
                continue;
            }
            if let Some(e) = std::fs::read(dir.join(file)).ok().and_then(|b| image_entry(Arc::from(b))) {
                out.push(e);
            }
        }
    }
    out
}

/// Ghi lịch sử: ảnh mới thành file, danh sách ghi ra file tạm rồi đổi tên (không bao giờ để lại file
/// dở), xoá ảnh không còn trong lịch sử.
pub fn save_to(dir: &Path, items: &[Content]) -> std::io::Result<()> {
    create_private_dir(dir)?;
    let mut keep = HashSet::new();
    let mut list = Vec::new();
    for c in items {
        match c {
            Content::Text(t) => list.push(serde_json::json!({ "text": t })),
            Content::Image { png, width, height, id } => {
                let file = format!("{id:016x}.png");
                let path = dir.join(&file);
                if !path.exists() {
                    write_private(&path, png)?;
                }
                list.push(serde_json::json!({ "image": file, "width": width, "height": height }));
                keep.insert(file);
            }
        }
    }
    let tmp = dir.join("history.json.tmp");
    write_private(&tmp, serde_json::Value::Array(list).to_string().as_bytes())?;
    std::fs::rename(&tmp, dir.join("history.json"))?;
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".png") && !keep.contains(&name) {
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
    tx: std::sync::mpsc::Sender<Vec<Content>>,
}

impl Store {
    /// Mở luồng: đọc lịch sử đã lưu rồi gọi `loaded` (ở luồng đó), sau đó chờ lệnh ghi.
    pub fn spawn(loaded: impl FnOnce(Vec<Entry>) + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<Content>>();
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

    pub fn save(&self, items: &[Entry]) {
        let _ = self.tx.send(items.iter().map(|e| e.content.clone()).collect());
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
        let items = vec![Entry::text("dòng 1\ndòng 2 \"ngoặc\""), img.clone(), Entry::text("b")];
        save_to(&dir, &items.iter().map(|e| e.content.clone()).collect::<Vec<_>>()).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let json = dir.join("history.json");
        assert_eq!(std::fs::metadata(&json).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(dir.join(format!("{id:016x}.png")).exists());
        let loaded = load_from(&dir);
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].content, items[0].content);
        assert_eq!(loaded[1].content, items[1].content);
        assert!(loaded[1].thumb.is_some());
        // Bỏ ảnh khỏi lịch sử: file ảnh bị xoá.
        save_to(&dir, &[Content::Text("b".into())]).unwrap();
        assert!(!dir.join(format!("{id:016x}.png")).exists());
        assert_eq!(load_from(&dir).len(), 1);
        // File hỏng hay đường dẫn lạ: bỏ qua.
        std::fs::write(&json, r#"[{"image":"../../etc/passwd"},{"text":"ok"}]"#).unwrap();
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
    }
}
