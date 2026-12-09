//! Đọc thông tin máy cho tre-prefetch: ổ chứa `/` có phải ổ quay không, các hệ thống file trên đĩa,
//! lúc người dùng vào phiên (logind). Phần phân tích chữ tách riêng để test được.

use std::path::{Path, PathBuf};

/// Hệ thống file trên đĩa mà fanotify theo dõi được cả hệ thống file (`FAN_MARK_FILESYSTEM`).
const DISK_FS: [&str; 5] = ["ext4", "btrfs", "xfs", "f2fs", "bcachefs"];

/// Một dòng của /proc/self/mountinfo: số thiết bị (`major:minor`), chỗ gắn, kiểu, nguồn.
struct Mount<'a> {
    dev: &'a str,
    point: &'a str,
    fstype: &'a str,
    source: &'a str,
}

fn mounts(info: &str) -> impl Iterator<Item = Mount<'_>> {
    info.lines().filter_map(|l| {
        let (left, right) = l.split_once(" - ")?;
        let left: Vec<&str> = left.split(' ').collect();
        let mut right = right.split(' ');
        Some(Mount { dev: left.get(2)?, point: left.get(4)?, fstype: right.next()?, source: right.next()? })
    })
}

/// Nguồn gắn ở `/` (gắn chồng thì lấy lớp trên cùng).
fn root_source(info: &str) -> Option<&str> {
    mounts(info).filter(|m| m.point == "/").last().map(|m| m.source)
}

/// Chỗ gắn của mỗi hệ thống file trên đĩa (mỗi thiết bị một lần), chỗ gắn ngắn nhất trước.
fn disk_mount_points(info: &str) -> Vec<PathBuf> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    let mut all: Vec<Mount> = mounts(info).filter(|m| DISK_FS.contains(&m.fstype) && m.source.starts_with("/dev/")).collect();
    all.sort_by_key(|m| m.point.len());
    for m in all {
        if !seen.contains(&m.dev) {
            seen.push(m.dev);
            out.push(PathBuf::from(unescape(m.point)));
        }
    }
    out
}

/// Chỗ gắn trong mountinfo ghi dấu cách, tab… dạng `\040`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Lúc (micro giây, đồng hồ CLOCK_MONOTONIC) phiên logind này bắt đầu, nếu đó là phiên của người dùng
/// ngồi trước máy: `CLASS=user`, không `REMOTE=1` (ssh), có giao diện hoặc màn hình chữ.
fn local_session_start(session: &str) -> Option<u64> {
    let get = |key: &str| session.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    let local = get("CLASS") == Some("user")
        && get("REMOTE") != Some("1")
        && matches!(get("TYPE"), Some("wayland" | "x11" | "tty" | "mir"));
    if !local {
        return None;
    }
    get("MONOTONIC")?.parse().ok()
}

/// UID của phiên logind này nếu đó là phiên của màn hình đăng nhập (`CLASS=greeter`).
fn greeter_uid(session: &str) -> Option<u32> {
    let get = |key: &str| session.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    (get("CLASS") == Some("greeter")).then(|| get("UID")?.parse().ok())?
}

/// UID của các phiên màn hình đăng nhập đang có (greetd chạy màn đăng nhập bằng user riêng).
pub fn greeter_uids() -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/run/systemd/sessions") else { return Vec::new() };
    let mut uids: Vec<u32> = dir
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().ends_with(".ref"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|s| greeter_uid(&s))
        .collect();
    uids.sort_unstable();
    uids.dedup();
    uids
}

/// Ổ chứa `/` là ổ quay (ổ cứng cơ): `queue/rotational` của nó, phân vùng thì của ổ chứa phân vùng.
/// Không biết chắc thì coi là không.
pub fn root_is_rotational() -> bool {
    let Ok(info) = std::fs::read_to_string("/proc/self/mountinfo") else { return false };
    let Some(dev) = root_source(&info).and_then(|s| std::fs::canonicalize(s).ok()) else { return false };
    let Some(name) = dev.file_name() else { return false };
    let Ok(sys) = std::fs::canonicalize(Path::new("/sys/class/block").join(name)) else { return false };
    for dir in [Some(sys.as_path()), sys.parent()].into_iter().flatten() {
        if let Ok(v) = std::fs::read_to_string(dir.join("queue/rotational")) {
            return v.trim() == "1";
        }
    }
    false
}

/// Chỗ gắn của các hệ thống file trên đĩa của máy.
pub fn disk_mounts() -> Vec<PathBuf> {
    std::fs::read_to_string("/proc/self/mountinfo").map(|i| disk_mount_points(&i)).unwrap_or_default()
}

/// Lúc (giây, CLOCK_MONOTONIC) phiên đầu tiên của người dùng ngồi trước máy bắt đầu, nếu đã có.
pub fn session_start() -> Option<f64> {
    let dir = std::fs::read_dir("/run/systemd/sessions").ok()?;
    dir.flatten()
        .filter(|e| !e.file_name().to_string_lossy().ends_with(".ref"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|s| local_session_start(&s))
        .min()
        .map(|us| us as f64 / 1e6)
}

/// RAM lúc này.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub total: u64,
    /// RAM còn dùng được (`MemAvailable`: trống cộng phần bộ nhớ đệm kernel bỏ được), byte.
    pub available: u64,
    /// Áp lực RAM (PSI `some avg10`): phần trăm thời gian trong 10 giây qua có tiến trình phải chờ RAM.
    /// Kernel không có PSI thì không biết.
    pub pressure: Option<f64>,
}

/// RAM lúc này, từ /proc/meminfo và /proc/pressure/memory.
pub fn memory() -> Option<Memory> {
    let (total, available) = parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)?;
    let pressure = std::fs::read_to_string("/proc/pressure/memory").ok().and_then(|t| parse_pressure(&t));
    Some(Memory { total, available, pressure })
}

/// `MemTotal` và `MemAvailable` (byte) trong /proc/meminfo (`MemTotal:  8054400 kB`).
fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let kb = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .map(|v| v << 10)
    };
    Some((kb("MemTotal")?, kb("MemAvailable")?))
}

/// `avg10` của dòng `some` trong /proc/pressure/memory.
fn parse_pressure(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.starts_with("some "))?;
    line.split_whitespace().find_map(|f| f.strip_prefix("avg10="))?.parse().ok()
}

/// Đồng hồ CLOCK_MONOTONIC (giây), cùng đồng hồ với `MONOTONIC=` của logind.
pub fn monotonic() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // An toàn: chỉ ghi vào `ts`.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "\
38 1 8:2 / / rw,noatime shared:1 - ext4 /dev/sda2 rw
40 38 0:9 / /dev rw,nosuid shared:2 - devtmpfs devtmpfs rw
49 38 0:29 / /run rw,nosuid,nodev shared:11 - tmpfs tmpfs rw
60 38 8:3 / /home/a\\040b rw shared:12 - btrfs /dev/sda3 rw,subvol=/@home
61 38 8:3 /@cache /var/cache rw shared:13 - btrfs /dev/sda3 rw,subvol=/@cache
62 38 8:1 / /boot rw shared:14 - vfat /dev/sda1 rw
";

    #[test]
    fn finds_root_device_and_disk_filesystems_once_each() {
        assert_eq!(root_source(INFO), Some("/dev/sda2"));
        assert_eq!(disk_mount_points(INFO), [PathBuf::from("/"), PathBuf::from("/var/cache")]);
        let only_home = "60 38 8:3 / /home/a\\040b rw - btrfs /dev/sda3 rw\n";
        assert_eq!(disk_mount_points(only_home), [PathBuf::from("/home/a b")]);
    }

    #[test]
    fn memory_numbers_from_meminfo_and_pressure() {
        let meminfo = "MemTotal:        8054400 kB\nMemFree:         2171904 kB\nMemAvailable:    5393408 kB\nBuffers:            1024 kB\n";
        assert_eq!(parse_meminfo(meminfo), Some((8_054_400 << 10, 5_393_408 << 10)));
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None, "kernel quá cũ, không có MemAvailable");
        let psi = "some avg10=3.25 avg60=0.80 avg300=0.10 total=15317\nfull avg10=1.00 avg60=0.00 avg300=0.00 total=15058\n";
        assert_eq!(parse_pressure(psi), Some(3.25));
        assert_eq!(parse_pressure("full avg10=1.00\n"), None);
    }

    #[test]
    fn greeter_sessions_give_their_uid() {
        let greeter = "UID=954\nUSER=greeter\nACTIVE=1\nTYPE=wayland\nCLASS=greeter\n";
        assert_eq!(greeter_uid(greeter), Some(954));
        assert_eq!(greeter_uid("UID=1000\nUSER=datnt\nCLASS=user\n"), None);
        assert_eq!(greeter_uid("CLASS=greeter\n"), None);
    }

    #[test]
    fn only_local_user_sessions_count() {
        let session = |class: &str, remote: &str, kind: &str| {
            format!("UID=1000\nUSER=datnt\nACTIVE=1\nREMOTE={remote}\nTYPE={kind}\nCLASS={class}\nMONOTONIC=53040530\n")
        };
        assert_eq!(local_session_start(&session("user", "0", "wayland")), Some(53_040_530));
        assert_eq!(local_session_start(&session("user", "1", "tty")), None, "ssh");
        assert_eq!(local_session_start(&session("greeter", "0", "wayland")), None, "màn đăng nhập");
        assert_eq!(local_session_start(&session("manager", "0", "unspecified")), None, "systemd --user");
    }
}
