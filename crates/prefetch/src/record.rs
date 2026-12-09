//! Ghi lại các file được đọc lúc vào phiên, hay lúc một app mở. fanotify báo mọi lần mở file trên các
//! hệ thống file của đĩa (của mọi chương trình), ghi đường dẫn và lúc mở lần đầu; hết giờ ghi thì hỏi
//! `mincore` xem đoạn nào của mỗi file đang nằm trong bộ nhớ đệm: máy vừa bật (hay file của app còn
//! nguội) nên đó chính là phần đã được đọc. Cách của systemd-readahead ngày trước.
//!
//! Nhưng bộ nhớ đệm có nhiều hơn phần chương trình cần: kernel đọc dư quanh mỗi chỗ được đọc (với file
//! ánh xạ: cả `read_ahead_kb` quanh trang cần, lapHP đặt 8 MB), và file đã nằm sẵn trong RAM (gói lúc vào
//! phiên vừa đọc trước cả file, app khác đang dùng) thì `mincore` thấy cả file. Đo trên lapHP: gói Brave
//! 761 MB, các tiến trình của Brave chỉ ánh xạ 362 MB trong đó. Nên trong lúc ghi, cứ vài giây xem bảng
//! trang của các tiến trình (/proc/PID/pagemap): trang thuộc vùng ánh xạ của một file mà không tiến
//! trình nào chạm tới thì bỏ khỏi gói. Trang ngoài mọi vùng ánh xạ (đọc bằng `read`) và 64 KB đầu file
//! (phần đầu file được đọc bằng `read` trước khi ánh xạ: ELF header, header font) giữ như cũ.
//!
//! File do màn hình đăng nhập mở (tiến trình của user màn đăng nhập, trước khi người dùng vào phiên)
//! vào giai đoạn riêng `pack::GREETER`, được đọc trước tiên: trên lapHP màn đăng nhập chờ nạp driver đồ
//! hoạ (Mesa, LLVM) 16 giây.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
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
    let page = page_size();
    let mut usage = Usage::new();
    // Xem bảng trang của mọi tiến trình mỗi `BOOT_SCAN` giây, khi có file mới được mở từ lần trước.
    let (mut scanned_at, mut scanned_files) = (f64::MIN, 0);
    // File màn hình đăng nhập mở (user của phiên logind `greeter`, hỏi lại mỗi giây tới khi vào phiên).
    let mut greeter_files: HashSet<PathBuf> = HashSet::new();
    let mut greeters: Vec<u32> = Vec::new();
    loop {
        let now = system::monotonic();
        if session.is_none() && now - checked >= 1.0 {
            greeters = system::greeter_uids();
        }
        if first_open.len() != scanned_files && now - scanned_at >= BOOT_SCAN {
            (scanned_at, scanned_files) = (now, first_open.len());
            for pid in all_pids().into_iter().filter(|&p| p != own as u32) {
                add_process(pid, &first_open, page, &mut usage);
            }
        }
        if session.is_none() && now - checked >= 1.0 {
            checked = now;
            session = system::session_start();
            if let Some(s) = session {
                println!("Phiên bắt đầu lúc {s:.1} giây sau khi bật máy; ghi thêm {} giây.", opts.window.as_secs());
            }
        }
        match session {
            Some(s) if now >= s + opts.window.as_secs_f64() => {
                for pid in all_pids().into_iter().filter(|&p| p != own as u32) {
                    add_process(pid, &first_open, page, &mut usage);
                }
                break;
            }
            None if now - started >= opts.give_up.as_secs_f64() => {
                return Err(format!("{} phút không ai vào phiên: không ghi.", opts.give_up.as_secs() / 60));
            }
            _ => {}
        }
        wait(&fan, 500);
        let before_login = session.is_none();
        drain(&fan, &mut buf, own, &mut overflow, |pid, path| {
            if before_login && !greeters.is_empty() && uid_of(pid).is_some_and(|u| greeters.contains(&u)) {
                greeter_files.insert(path.clone());
            }
            first_open.entry(path.clone()).or_insert_with(|| {
                order.push(path);
                now
            });
        })?;
    }
    drop(fan);
    if overflow {
        println!("fanotify tràn hàng đợi: thiếu vài file.");
    }
    let start = session.unwrap_or(started);
    Ok(entries_of(&order, &first_open, start, &opts.skip_dir, started_wall, &usage, &greeter_files))
}

/// Chủ của tiến trình (đã thoát thì không biết).
fn uid_of(pid: i32) -> Option<u32> {
    std::fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid())
}

/// Ghi theo một app (`record_app`).
pub struct AppOptions {
    /// Tiến trình vừa mở app (compositor chạy `sh -c lệnh`): app là nó và mọi tiến trình con cháu.
    pub root: u32,
    /// Ghi chừng này kể từ lúc bắt đầu.
    pub window: Duration,
    pub skip_dir: PathBuf,
}

/// Ghi lại các file một app đọc trong `window` đầu kể từ lúc nó mở: file tiến trình của nó mở
/// (fanotify, chỉ tính tiến trình `root` và con cháu), cộng file các tiến trình đó ánh xạ (xem mỗi
/// giây: chương trình, thư viện, .pak mở ngay lúc exec, trước khi kịp theo dõi; app có thể thoát trước
/// khi hết giờ), và trang nào của các file đó được chạm tới (cùng lúc, qua /proc/PID/pagemap). Giai
/// đoạn tính theo lúc mở kể từ khi bắt đầu ghi.
pub fn record_app(opts: &AppOptions) -> Result<Vec<Entry>, String> {
    let started = system::monotonic();
    let started_wall = SystemTime::now();
    let fan = watch()?;
    let mut family = Family::new(opts.root);
    let mut first_open: HashMap<PathBuf, f64> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut overflow = false;
    let own = std::process::id() as i32;
    let mut buf = vec![0u64; 8192];
    let end = started + opts.window.as_secs_f64();
    // Chương trình và thư viện ánh xạ từ trước khi theo dõi: coi như mở lúc đầu, xếp trước.
    let mut early: Vec<PathBuf> = Vec::new();
    let mut mapped_at = f64::MIN;
    let page = page_size();
    let mut usage = Usage::new();
    loop {
        let now = system::monotonic();
        if now - mapped_at >= 1.0 || now >= end {
            mapped_at = now;
            for pid in family.alive() {
                let Ok(maps) = std::fs::read_to_string(format!("/proc/{pid}/maps")) else { continue };
                for path in maps_paths(&maps) {
                    if !first_open.contains_key(&path) {
                        first_open.insert(path.clone(), started);
                        early.push(path);
                    }
                }
                add_mappings(pid, &maps, &first_open, page, &mut usage);
            }
        }
        if now >= end {
            break;
        }
        wait(&fan, 500);
        drain(&fan, &mut buf, own, &mut overflow, |pid, path| {
            if family.contains(pid as u32) {
                first_open.entry(path.clone()).or_insert_with(|| {
                    order.push(path);
                    now
                });
            }
        })?;
    }
    drop(fan);
    if overflow {
        println!("fanotify tràn hàng đợi: thiếu vài file.");
    }
    early.extend(order);
    Ok(entries_of(&early, &first_open, started, &opts.skip_dir, started_wall, &usage, &HashSet::new()))
}

/// Các mục của gói: file trong `order` (thứ tự mở lần đầu) còn đoạn nằm trong bộ nhớ đệm mà chương
/// trình đã dùng (`usage`); giai đoạn `GREETER` cho file màn đăng nhập mở (`greeter`), còn lại tính
/// theo lúc mở lần đầu kể từ `start`.
fn entries_of(
    order: &[PathBuf],
    first_open: &HashMap<PathBuf, f64>,
    start: f64,
    skip_dir: &Path,
    started_wall: SystemTime,
    usage: &Usage,
    greeter: &HashSet<PathBuf>,
) -> Vec<Entry> {
    let page = page_size();
    let mut cached = 0;
    let mut entries: Vec<Entry> = order
        .iter()
        .filter(|p| usable(p, skip_dir))
        .filter_map(|p| {
            let (e, all) = resident(p, page, started_wall, usage.get(p))?;
            cached += all;
            let phase = if greeter.contains(p) { pack::GREETER } else { pack::phase(first_open[p] - start) };
            Some(Entry { phase, ..e }).filter(|e| !e.ranges.is_empty())
        })
        .collect();
    let kept: u64 = entries.iter().map(Entry::bytes).sum();
    if cached > kept {
        println!(
            "Bộ nhớ đệm có {:.1} MB của các file này, chương trình chỉ dùng {:.1} MB: bỏ phần đọc dư.",
            cached as f64 / (1 << 20) as f64,
            kept as f64 / (1 << 20) as f64
        );
    }
    // Xếp theo giai đoạn, trong mỗi giai đoạn giữ thứ tự mở lần đầu (sort ổn định).
    entries.sort_by_key(|e| e.phase);
    entries
}

/// Xem bảng trang mỗi chừng này giây khi ghi lúc vào phiên (mọi tiến trình; ghi theo app thì mỗi giây).
const BOOT_SCAN: f64 = 10.0;
/// Trang của file nằm trong vùng ánh xạ của một tiến trình.
const COVERED: u8 = 1;
/// Trang đó đã được chạm tới: có trong bảng trang (hay đã chép riêng rồi đưa ra swap).
const USED: u8 = 2;
/// Bit của một mục /proc/PID/pagemap (Documentation/admin-guide/mm/pagemap.rst).
const PM_PRESENT: u64 = 1 << 63;
const PM_SWAP: u64 = 1 << 62;
/// 64 KB đầu file giữ nguyên dù không được chạm qua vùng ánh xạ: được đọc bằng `read` trước khi ánh xạ.
const HEAD_KEEP: u64 = 64 << 10;
/// Đọc pagemap từng khúc chừng này trang.
const PAGEMAP_CHUNK: u64 = 16 << 10;
/// Không theo dõi trang quá chỗ này của file (file ánh xạ cỡ hàng trăm GB).
const MAX_PAGES: u64 = 1 << 26;

/// Trang nào của mỗi file đã được ánh xạ / chạm tới (`COVERED`, `USED`, mỗi byte một trang của file),
/// theo đường dẫn; `ino` để không lẫn hai file khác nhau cùng một đường dẫn (file bị thay giữa chừng).
struct FileUse {
    ino: u64,
    pages: Vec<u8>,
}

type Usage = HashMap<PathBuf, FileUse>;

/// Một vùng ánh xạ file trong /proc/PID/maps.
#[derive(Debug, PartialEq)]
struct Vma<'a> {
    start: u64,
    end: u64,
    /// Vị trí trong file của đầu vùng, byte.
    offset: u64,
    ino: u64,
    path: &'a str,
}

/// `địa_chỉ_đầu-địa_chỉ_cuối quyền vị_trí thiết_bị inode   đường_dẫn`; chỉ vùng của file thường.
fn parse_vma(line: &str) -> Option<Vma<'_>> {
    let mut f = line.splitn(6, ' ');
    let (start, end) = f.next()?.split_once('-')?;
    let _perms = f.next()?;
    let offset = u64::from_str_radix(f.next()?, 16).ok()?;
    let _dev = f.next()?;
    let ino = f.next()?.parse().ok().filter(|i| *i != 0)?;
    let path = f.next()?.trim();
    if !path.starts_with('/') || path.ends_with(" (deleted)") {
        return None;
    }
    Some(Vma { start: u64::from_str_radix(start, 16).ok()?, end: u64::from_str_radix(end, 16).ok()?, offset, ino, path })
}

/// Các pid đang chạy.
fn all_pids() -> Vec<u32> {
    std::fs::read_dir("/proc")
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
        .unwrap_or_default()
}

/// Ghi vào `usage` trang nào của các file trong `wanted` mà tiến trình `pid` ánh xạ và đã chạm tới.
fn add_process<V>(pid: u32, wanted: &HashMap<PathBuf, V>, page: u64, usage: &mut Usage) {
    if let Ok(maps) = std::fs::read_to_string(format!("/proc/{pid}/maps")) {
        add_mappings(pid, &maps, wanted, page, usage);
    }
}

/// Như `add_process`, với /proc/PID/maps đã đọc.
fn add_mappings<V>(pid: u32, maps: &str, wanted: &HashMap<PathBuf, V>, page: u64, usage: &mut Usage) {
    let mut pagemap = None;
    let mut buf: Vec<u8> = Vec::new();
    for vma in maps.lines().filter_map(parse_vma) {
        let path = Path::new(vma.path);
        if !wanted.contains_key(path) || vma.end <= vma.start {
            continue;
        }
        if pagemap.is_none() {
            // Tiến trình đã thoát, hay không được đọc: bỏ qua cả tiến trình.
            let Ok(f) = std::fs::File::open(format!("/proc/{pid}/pagemap")) else { return };
            pagemap = Some(f);
        }
        let Some(file) = &pagemap else { return };
        let used = usage.entry(path.to_path_buf()).or_insert_with(|| FileUse { ino: vma.ino, pages: Vec::new() });
        if used.ino != vma.ino {
            continue;
        }
        let (first_page, count) = (vma.offset / page, (vma.end - vma.start) / page);
        let mut done = 0;
        while done < count {
            let n = (count - done).min(PAGEMAP_CHUNK);
            buf.resize(n as usize * 8, 0);
            if file.read_exact_at(&mut buf, (vma.start / page + done) * 8).is_err() {
                break;
            }
            for (j, word) in buf.as_chunks::<8>().0.iter().enumerate() {
                mark(&mut used.pages, first_page + done + j as u64, u64::from_ne_bytes(*word));
            }
            done += n;
        }
    }
}

/// Đánh dấu trang thứ `index` của file theo mục pagemap `word` của nó.
fn mark(pages: &mut Vec<u8>, index: u64, word: u64) {
    if index >= MAX_PAGES {
        return;
    }
    let i = index as usize;
    if pages.len() <= i {
        pages.resize(i + 1, 0);
    }
    pages[i] |= COVERED;
    if word & (PM_PRESENT | PM_SWAP) != 0 {
        pages[i] |= USED;
    }
}

/// Bỏ khỏi kết quả `mincore` (`resident`, bit thấp: trang trong bộ nhớ đệm) các trang nằm trong vùng ánh
/// xạ mà không tiến trình nào chạm tới, trừ `head` trang đầu file.
fn drop_untouched(resident: &mut [u8], used: &[u8], head: usize) {
    for (i, (r, u)) in resident.iter_mut().zip(used).enumerate() {
        if i >= head && *u & COVERED != 0 && *u & USED == 0 {
            *r &= !1;
        }
    }
}

/// Chờ tới khi fanotify có sự kiện, tối đa `ms` mili giây.
fn wait(fan: &OwnedFd, ms: i32) {
    let mut poll = libc::pollfd { fd: fan.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // An toàn: một pollfd hợp lệ.
    unsafe { libc::poll(&mut poll, 1, ms) };
}

/// Đọc hết các sự kiện đang chờ: `seen(pid, đường dẫn)` cho mỗi lần một chương trình khác mở file.
/// Hàng đợi tràn thì bật `overflow`.
fn drain(fan: &OwnedFd, buf: &mut [u64], own: i32, overflow: &mut bool, mut seen: impl FnMut(i32, PathBuf)) -> Result<(), String> {
    loop {
        // An toàn: đọc vào đệm của mình, đúng cỡ.
        let n = unsafe { libc::read(fan.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len() * 8) };
        if n <= 0 {
            return Ok(());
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
                *overflow = true;
            }
            if ev.fd >= 0 {
                // An toàn: kernel mở fd này cho mình, mình đóng nó.
                let fd = unsafe { OwnedFd::from_raw_fd(ev.fd) };
                if ev.pid != own
                    && let Ok(path) = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
                {
                    seen(ev.pid, path);
                }
            }
            off += ev.event_len as usize;
        }
    }
}

/// Tiến trình `root` và con cháu của nó, hỏi theo cha của từng tiến trình (/proc/PID/stat). Nhớ kết
/// quả từng pid đã hỏi. Tiến trình mà cha đã thoát (được init nhận nuôi) thì không còn tính.
struct Family {
    root: u32,
    known: HashMap<u32, bool>,
}

impl Family {
    fn new(root: u32) -> Self {
        Self { root, known: HashMap::new() }
    }

    fn contains(&mut self, pid: u32) -> bool {
        let root = self.root;
        let known = &self.known;
        let parent = |p: u32| std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| parse_ppid(&s));
        let (result, chain) = lineage(pid, root, |p| known.get(&p).copied(), parent);
        for p in chain {
            self.known.insert(p, result);
        }
        result
    }

    /// Các tiến trình của app còn chạy.
    fn alive(&mut self) -> Vec<u32> {
        all_pids().into_iter().filter(|&p| self.contains(p)).collect()
    }
}

/// `pid` có phải `root` hay con cháu của nó không, đi ngược theo `parent` (tối đa 64 đời), dừng sớm ở
/// pid đã biết (`known`). Trả về kết quả và các pid đã đi qua (để nhớ).
fn lineage(pid: u32, root: u32, known: impl Fn(u32) -> Option<bool>, parent: impl Fn(u32) -> Option<u32>) -> (bool, Vec<u32>) {
    let mut chain = Vec::new();
    let mut p = pid;
    for _ in 0..64 {
        if p == root {
            return (true, chain);
        }
        if let Some(k) = known(p) {
            return (k, chain);
        }
        if p <= 1 {
            break;
        }
        chain.push(p);
        match parent(p) {
            Some(pp) => p = pp,
            None => break,
        }
    }
    (false, chain)
}

/// Cha của tiến trình, từ /proc/PID/stat (`pid (tên) trạng_thái ppid …`; tên có thể chứa dấu cách,
/// dấu ngoặc).
fn parse_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut f = rest.split_whitespace();
    f.next()?;
    f.next()?.parse().ok()
}

/// Các file thường được ánh xạ trong /proc/PID/maps (cột thứ sáu là đường dẫn), mỗi file một lần.
fn maps_paths(maps: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    maps.lines()
        .filter_map(|l| l.split_whitespace().nth(5).map(|_| l))
        .filter_map(|l| l.find(" /").map(|i| l[i + 1..].trim_end()))
        .filter(|p| !p.ends_with(" (deleted)"))
        .filter(|p| seen.insert(p.to_string()))
        .map(PathBuf::from)
        .collect()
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

/// Các đoạn của file đang nằm trong bộ nhớ đệm, bỏ trang trong vùng ánh xạ mà không ai chạm tới
/// (`used`), kèm số byte trước khi bỏ. Bỏ file rỗng, không phải file thường, và file bị sửa trong lúc
/// ghi (log, cache: lần sau nội dung đã khác).
fn resident(path: &Path, page: u64, started: SystemTime, used: Option<&FileUse>) -> Option<(Entry, u64)> {
    let file = open(path)?;
    let meta = file.metadata().ok()?;
    let size = meta.len();
    if !meta.is_file() || size == 0 || meta.modified().is_ok_and(|m| m >= started) {
        return None;
    }
    // An toàn: ánh xạ chỉ để hỏi mincore, không đọc qua nó (không làm đĩa phải đọc), gỡ ngay sau đó.
    let mut pages = unsafe {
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
    let all: u64 = pack::resident_ranges(&pages, page, size, pack::MERGE_GAP).iter().map(|r| r.1).sum();
    if all == 0 {
        return None;
    }
    if let Some(used) = used.filter(|u| u.ino == meta.ino()) {
        drop_untouched(&mut pages, &used.pages, HEAD_KEEP.div_ceil(page) as usize);
    }
    let ranges = pack::resident_ranges(&pages, page, size, pack::MERGE_GAP);
    let mtime = (meta.mtime(), meta.mtime_nsec() as u32);
    Some((Entry { phase: 0, dev: meta.dev(), ino: meta.ino(), size, mtime, ranges, path: path.to_path_buf() }, all))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_pid_survives_odd_process_names() {
        assert_eq!(parse_ppid("4242 (brave) S 4100 4242 4100 0 -1"), Some(4100));
        assert_eq!(parse_ppid("77 (Web Content (x)) R 12 77 12 0"), Some(12));
        assert_eq!(parse_ppid("garbage"), None);
    }

    #[test]
    fn family_is_the_root_and_its_descendants() {
        // 1 ← 50 (compositor) ← 100 (sh, root) ← 101 (brave) ← 102 (zygote) ; 1 ← 300 (khác)
        let parents: HashMap<u32, u32> = [(50, 1), (100, 50), (101, 100), (102, 101), (300, 1)].into();
        let parent = |p: u32| parents.get(&p).copied();
        assert_eq!(lineage(102, 100, |_| None, parent), (true, vec![102, 101]));
        assert_eq!(lineage(100, 100, |_| None, parent), (true, vec![]));
        assert!(!lineage(300, 100, |_| None, parent).0);
        assert!(!lineage(50, 100, |_| None, parent).0, "cha của root không thuộc app");
        assert!(!lineage(999, 100, |_| None, parent).0, "tiến trình đã thoát");
        // Dừng ở pid đã biết.
        assert_eq!(lineage(102, 100, |p| (p == 101).then_some(true), parent), (true, vec![102]));
    }

    #[test]
    fn mapped_files_once_each_without_anonymous_or_deleted() {
        let maps = "\
5600000000-5600001000 r--p 00000000 08:02 1311 /opt/brave-bin/brave
5600001000-5600002000 r-xp 00001000 08:02 1311 /opt/brave-bin/brave
7f00000000-7f00001000 rw-p 00000000 00:00 0
7f00002000-7f00003000 r--p 00000000 08:02 99 /usr/share/fonts/TTF/Roboto Mono.ttf
7f00004000-7f00005000 rw-s 00000000 00:01 7 /memfd:shm (deleted)
7ffd00000000-7ffd00021000 rw-p 00000000 00:00 0 [stack]
";
        let paths: Vec<String> = maps_paths(maps).iter().map(|p| p.display().to_string()).collect();
        assert_eq!(paths, ["/opt/brave-bin/brave", "/usr/share/fonts/TTF/Roboto Mono.ttf"]);
    }

    #[test]
    fn file_mappings_are_parsed_with_offset_and_inode() {
        let line = "5600001000-5600003000 r-xp 00001000 08:02 1311                       /opt/brave-bin/brave";
        let vma = Vma { start: 0x5600001000, end: 0x5600003000, offset: 0x1000, ino: 1311, path: "/opt/brave-bin/brave" };
        assert_eq!(parse_vma(line), Some(vma));
        let spaced = "7f00002000-7f00003000 r--p 00000000 08:02 99 /usr/share/fonts/TTF/Roboto Mono.ttf";
        assert_eq!(parse_vma(spaced).map(|v| v.path), Some("/usr/share/fonts/TTF/Roboto Mono.ttf"));
        for other in [
            "7f00000000-7f00001000 rw-p 00000000 00:00 0 ",
            "7f00000000-7f00001000 rw-p 00000000 00:00 0",
            "7ffd00000000-7ffd00021000 rw-p 00000000 00:00 0                          [stack]",
            "7f00004000-7f00005000 rw-s 00000000 00:01 7 /memfd:shm (deleted)",
            "7f00004000-7f00005000 r--p 00000000 08:02 7 /usr/lib/libold.so (deleted)",
        ] {
            assert_eq!(parse_vma(other), None, "{other}");
        }
    }

    #[test]
    fn only_untouched_mapped_pages_are_dropped() {
        let mut used = Vec::new();
        mark(&mut used, 2, PM_PRESENT);
        mark(&mut used, 3, 0);
        mark(&mut used, 4, PM_SWAP);
        mark(&mut used, 6, 0);
        mark(&mut used, MAX_PAGES, PM_PRESENT);
        assert_eq!(used, [0, 0, COVERED | USED, COVERED, COVERED | USED, 0, COVERED]);
        // trang 0–7 đều trong bộ nhớ đệm; trang 0–1 ngoài vùng ánh xạ (đọc bằng read): giữ;
        // trang 3, 6 ánh xạ mà không ai chạm: bỏ; trang 7 quá phần đã biết: giữ.
        let mut resident = vec![1u8; 8];
        drop_untouched(&mut resident, &used, 0);
        assert_eq!(resident, [1, 1, 1, 0, 1, 1, 0, 1]);
        let mut resident = vec![1u8; 8];
        drop_untouched(&mut resident, &used, 4);
        assert_eq!(resident, [1, 1, 1, 1, 1, 1, 0, 1], "đầu file giữ nguyên");
    }

    /// Ánh xạ một file 8 MB (đang nằm cả trong bộ nhớ đệm vì vừa ghi), chỉ chạm một trang ở giữa:
    /// pagemap của chính tiến trình này cho biết trang đó (và các trang kernel ánh xạ kèm quanh nó,
    /// fault-around, tối đa 2 MB) đã được chạm, đầu và cuối file thì không; gói chỉ còn phần quanh
    /// trang đó và 64 KB đầu file.
    #[test]
    fn pagemap_of_a_live_mapping_keeps_only_the_touched_part() {
        let page = page_size();
        let pages = 2048;
        let dir = std::env::temp_dir().join(format!("tre-prefetch-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mapped.bin"), vec![7u8; (pages * page) as usize]).unwrap();
        let path = dir.join("mapped.bin").canonicalize().unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let len = (pages * page) as usize;
        // An toàn: ánh xạ file của mình, chỉ đọc một byte trong vùng, gỡ trước khi đóng file.
        let addr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        assert_ne!(addr, libc::MAP_FAILED);
        let byte = unsafe { std::ptr::read_volatile(addr.cast::<u8>().add((1000 * page) as usize)) };
        assert_eq!(byte, 7);
        let wanted: HashMap<PathBuf, ()> = [(path.clone(), ())].into();
        let mut usage = Usage::new();
        add_process(std::process::id(), &wanted, page, &mut usage);
        unsafe { libc::munmap(addr, len) };
        let used = &usage[&path];
        assert_eq!(used.pages.len(), pages as usize);
        assert!(used.pages.iter().all(|u| u & COVERED != 0));
        assert_ne!(used.pages[1000] & USED, 0, "trang đã đọc");
        assert_eq!(used.pages[0] & USED, 0, "đầu file chưa chạm");
        assert_eq!(used.pages[2000] & USED, 0, "cuối file chưa chạm");

        let later = SystemTime::now() + Duration::from_secs(5);
        let (entry, all) = resident(&path, page, later, Some(used)).unwrap();
        assert_eq!(all, pages * page, "mincore: cả file trong bộ nhớ đệm");
        assert!(entry.ranges.iter().any(|&(o, l)| o <= 1000 * page && 1000 * page < o + l));
        assert_eq!(entry.ranges[0].0, 0, "64 KB đầu file");
        assert!(entry.bytes() <= HEAD_KEEP + (2 << 20) + 2 * pack::MERGE_GAP, "{} byte", entry.bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
