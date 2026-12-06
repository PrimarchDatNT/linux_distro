//! Ghi lại các file được đọc lúc vào phiên. fanotify báo mọi lần mở file trên các hệ thống file của
//! đĩa (của mọi chương trình), ghi đường dẫn và lúc mở lần đầu; hết giờ ghi thì hỏi `mincore` xem đoạn
//! nào của mỗi file đang nằm trong bộ nhớ đệm: máy vừa bật nên đó chính là phần đã được đọc. Cách của
//! systemd-readahead ngày trước.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::pack::{self, Entry};
use crate::system;

pub struct Options {
    /// Coi như phiên bắt đầu ngay lúc này (chạy tay để thử), không chờ logind báo.
    pub now: bool,
    /// Ghi tới chừng này sau khi phiên bắt đầu.
    pub window: Duration,
    /// Chừng này mà chưa ai vào phiên thì thôi, không ghi gì.
    pub give_up: Duration,
    /// Bỏ qua file trong thư mục này (gói của chính tre-prefetch).
    pub skip_dir: PathBuf,
}

pub fn record(opts: &Options) -> Result<Vec<Entry>, String> {
    let started = system::monotonic();
    let started_wall = SystemTime::now();
    let fan = watch()?;
    let mut first_open: HashMap<PathBuf, f64> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut session = opts.now.then_some(started);
    let mut checked = 0.0;
    let mut overflow = false;
    let own = std::process::id() as i32;
    // Đệm đọc sự kiện căn theo u64 như struct fanotify_event_metadata cần.
    let mut buf = vec![0u64; 8192];
    loop {
        let now = system::monotonic();
        if session.is_none() && now - checked >= 1.0 {
            checked = now;
            session = system::session_start();
            if let Some(s) = session {
                println!("Phiên bắt đầu lúc {s:.1} giây sau khi bật máy; ghi thêm {} giây.", opts.window.as_secs());
            }
        }
        match session {
            Some(s) if now >= s + opts.window.as_secs_f64() => break,
            None if now - started >= opts.give_up.as_secs_f64() => {
                return Err(format!("{} phút không ai vào phiên: không ghi.", opts.give_up.as_secs() / 60));
            }
            _ => {}
        }
        let mut poll = libc::pollfd { fd: fan.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // An toàn: một pollfd hợp lệ.
        unsafe { libc::poll(&mut poll, 1, 500) };
        loop {
            // An toàn: đọc vào đệm của mình, đúng cỡ.
            let n = unsafe { libc::read(fan.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len() * 8) };
            if n <= 0 {
                break;
            }
            let bytes = n as usize;
            let base = buf.as_ptr().cast::<u8>();
            let mut off = 0;
            let head = std::mem::size_of::<libc::fanotify_event_metadata>();
            while off + head <= bytes {
                // An toàn: kernel ghi các struct liền nhau trong `bytes` byte đầu của đệm.
                let ev: libc::fanotify_event_metadata = unsafe { std::ptr::read_unaligned(base.add(off).cast()) };
                if ev.vers != libc::FANOTIFY_METADATA_VERSION || ev.event_len == 0 {
                    return Err("fanotify trả về dữ liệu lạ.".into());
                }
                if ev.mask & libc::FAN_Q_OVERFLOW != 0 {
                    overflow = true;
                }
                if ev.fd >= 0 {
                    // An toàn: kernel mở fd này cho mình, mình đóng nó.
                    let fd = unsafe { OwnedFd::from_raw_fd(ev.fd) };
                    if ev.pid != own
                        && let Ok(path) = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
                    {
                        first_open.entry(path.clone()).or_insert_with(|| {
                            order.push(path);
                            now
                        });
                    }
                }
                off += ev.event_len as usize;
            }
        }
    }
    drop(fan);
    if overflow {
        println!("fanotify tràn hàng đợi: thiếu vài file.");
    }
    let session = session.unwrap_or(started);
    let page = page_size();
    let mut entries: Vec<Entry> = order
        .iter()
        .filter(|p| usable(p, &opts.skip_dir))
        .filter_map(|p| resident(p, page, started_wall).map(|e| Entry { phase: pack::phase(first_open[p] - session), ..e }))
        .collect();
    // Xếp theo giai đoạn, trong mỗi giai đoạn giữ thứ tự mở lần đầu (sort ổn định).
    entries.sort_by_key(|e| e.phase);
    Ok(entries)
}

/// Mở fanotify, theo dõi lần mở file trên mọi hệ thống file của đĩa.
fn watch() -> Result<OwnedFd, String> {
    let flags = libc::FAN_CLASS_NOTIF | libc::FAN_CLOEXEC | libc::FAN_NONBLOCK | libc::FAN_UNLIMITED_QUEUE;
    let event_flags = (libc::O_RDONLY | libc::O_LARGEFILE | libc::O_CLOEXEC | libc::O_NOATIME) as u32;
    // An toàn: lời gọi hệ thống không đụng bộ nhớ của mình.
    let fd = unsafe { libc::fanotify_init(flags, event_flags) };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        return Err(format!("Không mở được fanotify (cần chạy bằng root): {e}"));
    }
    // An toàn: fd vừa mở, của riêng mình.
    let fan = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut marked = 0;
    for point in system::disk_mounts() {
        let Ok(c) = CString::new(point.as_os_str().as_bytes()) else { continue };
        // An toàn: đường dẫn kết thúc bằng NUL.
        let r = unsafe {
            libc::fanotify_mark(fan.as_raw_fd(), libc::FAN_MARK_ADD | libc::FAN_MARK_FILESYSTEM, libc::FAN_OPEN, libc::AT_FDCWD, c.as_ptr())
        };
        if r == 0 {
            marked += 1;
        } else {
            println!("Không theo dõi được {}: {}", point.display(), std::io::Error::last_os_error());
        }
    }
    if marked == 0 {
        return Err("Không theo dõi được hệ thống file nào.".into());
    }
    Ok(fan)
}

/// Đường dẫn đáng ghi: file còn đó, không phải của chính tre-prefetch, ghi lại được trong gói.
fn usable(path: &Path, skip_dir: &Path) -> bool {
    let s = path.as_os_str().as_bytes();
    !path.starts_with(skip_dir) && !s.ends_with(b" (deleted)") && path.to_str().is_some_and(|p| !p.contains(['\t', '\n']))
}

/// Các đoạn của file đang nằm trong bộ nhớ đệm. Bỏ file rỗng, không phải file thường, và file bị sửa
/// trong lúc ghi (log, cache: lần sau nội dung đã khác).
fn resident(path: &Path, page: u64, started: SystemTime) -> Option<Entry> {
    let file = open(path)?;
    let meta = file.metadata().ok()?;
    let size = meta.len();
    if !meta.is_file() || size == 0 || meta.modified().is_ok_and(|m| m >= started) {
        return None;
    }
    // An toàn: ánh xạ chỉ để hỏi mincore, không đọc qua nó (không làm đĩa phải đọc), gỡ ngay sau đó.
    let pages = unsafe {
        let addr = libc::mmap(std::ptr::null_mut(), size as usize, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0);
        if addr == libc::MAP_FAILED {
            return None;
        }
        let mut vec = vec![0u8; size.div_ceil(page) as usize];
        let r = libc::mincore(addr, size as usize, vec.as_mut_ptr());
        libc::munmap(addr, size as usize);
        if r != 0 {
            return None;
        }
        vec
    };
    let ranges = pack::resident_ranges(&pages, page, size, pack::MERGE_GAP);
    if ranges.is_empty() {
        return None;
    }
    let mtime = (meta.mtime(), meta.mtime_nsec() as u32);
    Some(Entry { phase: 0, dev: meta.dev(), ino: meta.ino(), size, mtime, ranges, path: path.to_path_buf() })
}

/// Mở để đọc mà không đổi giờ truy cập (chỉ root hay chủ file làm được, không được thì mở thường).
pub fn open(path: &Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME)
        .open(path)
        .or_else(|_| std::fs::File::open(path))
        .ok()
}

fn page_size() -> u64 {
    // An toàn: chỉ hỏi một con số.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if n > 0 { n as u64 } else { 4096 }
}
