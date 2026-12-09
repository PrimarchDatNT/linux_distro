//! Đọc trước theo từng app (`tre-prefetch apps`), cho máy có ổ cứng quay.
//!
//! Gói lúc vào phiên chỉ có những gì được đọc tới 90 giây sau khi vào phiên. App mở sau đó (trình
//! duyệt, editor…) lần đầu sau khi bật máy vẫn đọc hàng trăm MB, hàng nghìn file rải khắp đĩa, theo
//! thứ tự của nó: đầu đọc nhảy liên tục. Compositor mở app từ menu ứng dụng thì gửi một dòng
//! `launch PID APP` vào socket của dịch vụ này (`tre-prefetch-apps.socket`: systemd mở dịch vụ khi có
//! tin, dịch vụ rảnh 10 phút thì thoát):
//!
//! - app chưa có gói (hay gói đã cũ): ghi lại các file nó đọc trong 30 giây đầu (tiến trình PID và
//!   con cháu của nó, cộng chương trình và thư viện nó ánh xạ), lưu thành gói của app;
//! - có gói: đọc trước gói đó ngay lúc app đang khởi động, theo thứ tự trên đĩa, ở mức ưu tiên đọc đĩa
//!   bình thường (người dùng đang chờ app này). App cần tới file nào thì phần lớn đã nằm sẵn trong RAM.
//!
//! Gói ở /var/lib/tre/prefetch/apps/APP (chỉ root đọc được), cùng dạng với gói lúc vào phiên.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::pack::Entry;
use crate::{pack, record, replay};

/// Socket nhận tin (compositor cũng ghi đường dẫn này: crates/compositor/src/services/prefetch.rs).
pub const SOCKET: &str = "/run/tre-prefetch.sock";
pub const DIR: &str = "/var/lib/tre/prefetch/apps";
/// Ghi chừng này kể từ lúc app mở.
const WINDOW: Duration = Duration::from_secs(30);
/// Chừng này không có tin, không còn việc thì thoát (systemd mở lại khi có tin).
const IDLE_EXIT: Duration = Duration::from_secs(600);

/// Dịch vụ: nhận tin, mỗi app làm trong một luồng riêng; app đang được ghi / đọc trước thì bỏ tin mới
/// của nó.
pub fn serve() -> i32 {
    let listener = match listener() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let rotational = crate::system::root_is_rotational();
    if !rotational {
        println!("Ổ chứa / không phải ổ quay: không cần đọc trước, chỉ nhận tin rồi bỏ qua.");
    }
    let busy: Arc<Mutex<HashSet<String>>> = Arc::default();
    loop {
        let mut poll = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // An toàn: một pollfd hợp lệ.
        let ready = unsafe { libc::poll(&mut poll, 1, IDLE_EXIT.as_millis() as i32) };
        if ready == 0 {
            if busy.lock().is_ok_and(|b| b.is_empty()) {
                return 0;
            }
            continue;
        }
        let Ok((stream, _)) = listener.accept() else { continue };
        let Some((pid, app)) = read_request(&stream) else { continue };
        drop(stream);
        if !rotational || !busy.lock().is_ok_and(|mut b| b.insert(app.clone())) {
            continue;
        }
        let busy = Arc::clone(&busy);
        std::thread::spawn(move || {
            handle(pid, &app);
            if let Ok(mut b) = busy.lock() {
                b.remove(&app);
            }
        });
    }
}

/// Socket systemd đã mở sẵn (fd 3), không có thì tự mở (chạy tay bằng root để thử).
fn listener() -> Result<UnixListener, String> {
    let ours = std::env::var("LISTEN_PID").ok().and_then(|p| p.parse::<u32>().ok()) == Some(std::process::id());
    let fds: u32 = std::env::var("LISTEN_FDS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    if ours && fds >= 1 {
        // An toàn: systemd trao fd 3 (SD_LISTEN_FDS_START), đang nghe, cho riêng tiến trình này.
        return Ok(unsafe { UnixListener::from_raw_fd(3) });
    }
    if Path::new(SOCKET).exists() {
        if UnixStream::connect(SOCKET).is_ok() {
            return Err(format!("{SOCKET} đang có dịch vụ khác nghe (tre-prefetch-apps.socket?)."));
        }
        let _ = std::fs::remove_file(SOCKET);
    }
    let l = UnixListener::bind(SOCKET).map_err(|e| format!("Không mở được {SOCKET}: {e}"))?;
    let _ = std::fs::set_permissions(SOCKET, std::fs::Permissions::from_mode(0o666));
    Ok(l)
}

/// Đọc một tin. Chỉ nhận khi người gửi là root hay là chủ tiến trình PID: người dùng chỉ ghi / đọc
/// trước được cho app của chính mình.
fn read_request(stream: &UnixStream) -> Option<(u32, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(256)).read_line(&mut line).ok()?;
    let (pid, app) = parse_request(&line)?;
    let peer = peer_uid(stream)?;
    let owner = std::fs::metadata(format!("/proc/{pid}")).ok()?.uid();
    (peer == 0 || peer == owner).then(|| (pid, app.to_string()))
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // An toàn: kernel ghi tối đa `len` byte vào `cred` của mình.
    let r = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    (r == 0).then_some(cred.uid)
}

/// Ghi hay đọc trước cho app vừa mở.
fn handle(pid: u32, app: &str) {
    let path = Path::new(DIR).join(app);
    match crate::load_pack_at(&path) {
        Some((entries, age)) if age < crate::MAX_AGE => {
            crate::set_io_priority(false);
            let r = replay::replay(&entries);
            println!(
                "{app}: đọc trước {} file, {:.1} MB trong {:.1} giây ({} file đã đổi, {} file không còn).{}",
                r.files,
                crate::mb(r.bytes),
                r.secs,
                r.stale,
                r.missing,
                r.notes_text()
            );
            if r.stale + r.missing > (entries.len() as f64 * crate::MAX_STALE) as usize {
                println!("{app}: nhiều file đã đổi (app được cập nhật?): lần mở sau ghi lại.");
                let _ = std::fs::remove_file(&path);
            }
        }
        _ => {
            crate::set_io_priority(true);
            println!("{app}: ghi lại các file được đọc trong {} giây đầu.", WINDOW.as_secs());
            let opts = record::AppOptions { root: pid, window: WINDOW, skip_dir: crate::STATE_DIR.into() };
            let mut entries = match record::record_app(&opts) {
                Ok(e) => e,
                Err(e) => {
                    println!("{app}: {e}");
                    return;
                }
            };
            if entries.is_empty() {
                println!("{app}: không thấy file nào (app thoát ngay?): không ghi.");
                return;
            }
            let before = entries.len();
            pack::cap(&mut entries, max_bytes());
            if entries.len() < before {
                println!("{app}: gói giới hạn ở {} MB: bỏ {} file cần tới muộn nhất.", max_bytes() >> 20, before - entries.len());
            }
            match crate::save_pack_at(Path::new(DIR), &path, &entries) {
                Ok(()) => {
                    let bytes: u64 = entries.iter().map(Entry::bytes).sum();
                    println!("{app}: đã ghi {} file, {:.1} MB; lần mở sau sẽ đọc trước.", entries.len(), crate::mb(bytes));
                }
                Err(e) => println!("{app}: không ghi được {}: {e}", path.display()),
            }
        }
    }
}

/// Gói của một app lớn nhất bằng nửa gói lúc vào phiên (một phần tám RAM, không quá 768 MB).
fn max_bytes() -> u64 {
    crate::max_bytes() / 2
}

/// Gửi tin cho dịch vụ (`tre-prefetch launch PID APP`: thử tay, hay cho launcher khác).
pub fn send(pid: u32, app: &str) -> Result<(), String> {
    let msg = request(pid, app).ok_or_else(|| format!("Tên app không hợp lệ: {app}"))?;
    let mut s = UnixStream::connect(SOCKET).map_err(|e| format!("Không kết nối được {SOCKET}: {e}"))?;
    s.write_all(msg.as_bytes()).map_err(|e| format!("Không gửi được: {e}"))
}

/// Các gói app có trong máy (tên, mục, tuổi), xếp theo tên.
pub fn packs() -> Vec<(String, Vec<Entry>, Duration)> {
    let Ok(dir) = std::fs::read_dir(DIR) else { return Vec::new() };
    let mut out: Vec<(String, Vec<Entry>, Duration)> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| valid_app(name))
        .filter_map(|name| crate::load_pack_at(&PathBuf::from(DIR).join(&name)).map(|(entries, age)| (name, entries, age)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Dòng tin: `launch PID APP`.
pub fn request(pid: u32, app: &str) -> Option<String> {
    valid_app(app).then(|| format!("launch {pid} {app}\n"))
}

pub fn parse_request(line: &str) -> Option<(u32, &str)> {
    let mut f = line.trim_end_matches(['\n', '\r']).split(' ');
    if f.next()? != "launch" {
        return None;
    }
    let pid = f.next()?.parse().ok().filter(|p| *p > 1)?;
    let app = f.next().filter(|a| valid_app(a))?;
    f.next().is_none().then_some((pid, app))
}

/// Tên app dùng làm tên file gói: tên file .desktop (`brave-browser`, `dev.zed.Zed`, `code`). Chỉ chữ
/// cái, số và `.` `_` `+` `-`, không bắt đầu bằng `.` (file tạm của gói bắt đầu bằng `.`).
pub fn valid_app(id: &str) -> bool {
    (1..=128).contains(&id.len()) && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names_are_safe_file_names() {
        for ok in ["brave-browser", "dev.zed.Zed", "code", "org.kde.dolphin", "g++"] {
            assert!(valid_app(ok), "{ok}");
        }
        for bad in ["", ".brave.tmp", "../pack", "a/b", "có dấu", "a b", &"x".repeat(129)] {
            assert!(!valid_app(bad), "{bad}");
        }
    }

    #[test]
    fn requests_round_trip_and_odd_lines_are_refused() {
        let line = request(4242, "dev.zed.Zed").unwrap();
        assert_eq!(line, "launch 4242 dev.zed.Zed\n");
        assert_eq!(parse_request(&line), Some((4242, "dev.zed.Zed")));
        assert_eq!(request(1, "a b"), None);
        for bad in ["launch 4242", "launch x code", "launch 1 code", "launch 0 code", "start 42 code", "launch 42 code thêm", "launch 42 ../x"] {
            assert_eq!(parse_request(bad), None, "{bad}");
        }
    }
}
