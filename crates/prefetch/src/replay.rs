//! Đọc trước theo gói, từng giai đoạn. Trong mỗi giai đoạn: mở các file theo thứ tự inode (bảng inode
//! của ext4 nằm liền nhau trên đĩa, nên đầu đọc đi một chiều), hỏi FIEMAP xem mỗi đoạn nằm đâu trên đĩa,
//! rồi đọc các đoạn theo thứ tự đó vào bộ nhớ đệm. Đọc từng đợt nhỏ và chờ đợt đó xong mới gửi đợt sau:
//! gửi dồn cả trăm MB thì hàng đợi của ổ đĩa đầy việc của mình, app cần đọc phải xếp hàng sau dù mình
//! ở mức ưu tiên thấp nhất.

use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

use crate::pack::{Entry, PHASES};
use crate::record::open;

/// Mỗi đợt đọc nhiều nhất chừng này byte, chừng này đoạn.
const BATCH_BYTES: u64 = 8 << 20;
const BATCH_RANGES: usize = 32;

#[derive(Debug, Default)]
pub struct Report {
    pub files: usize,
    /// File đã đổi (cỡ hay giờ sửa khác lúc ghi) hay không còn: bỏ qua.
    pub stale: usize,
    pub missing: usize,
    pub bytes: u64,
    pub secs: f64,
}

pub fn replay(entries: &[Entry]) -> Report {
    raise_open_files_limit();
    let start = Instant::now();
    let mut report = Report::default();
    for phase in 0..PHASES {
        let mut list: Vec<&Entry> = entries.iter().filter(|e| e.phase == phase).collect();
        list.sort_by_key(|e| (e.dev, e.ino));
        let mut files = Vec::new();
        // (vị trí trên đĩa, file, vị trí trong file, độ dài)
        let mut reads: Vec<(u64, usize, u64, u64)> = Vec::new();
        for e in list {
            let Some(file) = open(&e.path) else {
                report.missing += 1;
                continue;
            };
            let unchanged = file.metadata().is_ok_and(|m| m.len() == e.size && (m.mtime(), m.mtime_nsec() as u32) == e.mtime);
            if !unchanged {
                report.stale += 1;
                continue;
            }
            let extents = extents(&file);
            for &(off, len) in &e.ranges {
                reads.push((physical_at(&extents, off), files.len(), off, len));
            }
            files.push(file);
        }
        report.files += files.len();
        reads.sort_unstable();
        for batch in batches(&reads) {
            for &(_, i, off, len) in batch {
                // An toàn: fd của file đang mở; kernel tự đọc vào bộ nhớ đệm, không ghi vào bộ nhớ của mình.
                unsafe { libc::readahead(files[i].as_raw_fd(), off as libc::off64_t, len as usize) };
                report.bytes += len;
            }
            // Chờ đợt này xong: đọc byte cuối của mỗi đoạn (đã nằm trong bộ nhớ đệm thì trả về ngay).
            for &(_, i, off, len) in batch {
                let mut byte = 0u8;
                // An toàn: đọc một byte vào biến của mình.
                unsafe { libc::pread(files[i].as_raw_fd(), (&mut byte as *mut u8).cast(), 1, (off + len - 1) as libc::off_t) };
            }
        }
    }
    report.secs = start.elapsed().as_secs_f64();
    report
}

/// Chia danh sách đọc thành từng đợt (`BATCH_BYTES`, `BATCH_RANGES`).
fn batches(reads: &[(u64, usize, u64, u64)]) -> Vec<&[(u64, usize, u64, u64)]> {
    let mut out = Vec::new();
    let (mut first, mut bytes) = (0, 0);
    for (i, r) in reads.iter().enumerate() {
        bytes += r.3;
        if i + 1 - first >= BATCH_RANGES || bytes >= BATCH_BYTES {
            out.push(&reads[first..=i]);
            (first, bytes) = (i + 1, 0);
        }
    }
    if first < reads.len() {
        out.push(&reads[first..]);
    }
    out
}

/// Vị trí trên đĩa của byte `off` trong file, theo danh sách extent (vị trí trong file, trên đĩa,
/// độ dài). Không biết thì xếp cuối.
fn physical_at(extents: &[(u64, u64, u64)], off: u64) -> u64 {
    extents
        .iter()
        .rev()
        .find(|(logical, _, _)| *logical <= off)
        .map(|(logical, physical, len)| physical + (off - logical).min(*len))
        .unwrap_or(u64::MAX)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FiemapExtent {
    logical: u64,
    physical: u64,
    length: u64,
    reserved64: [u64; 2],
    flags: u32,
    reserved: [u32; 3],
}

const MAX_EXTENTS: usize = 64;

#[repr(C)]
struct Fiemap {
    start: u64,
    length: u64,
    flags: u32,
    mapped_extents: u32,
    extent_count: u32,
    reserved: u32,
    extents: [FiemapExtent; MAX_EXTENTS],
}

/// `_IOWR('f', 11, struct fiemap)`.
const FS_IOC_FIEMAP: libc::c_ulong = 0xC020_660B;
const FIEMAP_EXTENT_LAST: u32 = 1;

/// Các extent của file (vị trí trong file, trên đĩa, độ dài), tối đa vài nghìn: đủ để xếp thứ tự đọc.
fn extents(file: &std::fs::File) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    let mut start = 0u64;
    while out.len() < 4096 {
        let empty = FiemapExtent { logical: 0, physical: 0, length: 0, reserved64: [0; 2], flags: 0, reserved: [0; 3] };
        let mut map = Fiemap {
            start,
            length: u64::MAX - start,
            flags: 0,
            mapped_extents: 0,
            extent_count: MAX_EXTENTS as u32,
            reserved: 0,
            extents: [empty; MAX_EXTENTS],
        };
        // An toàn: struct đúng bố cục kernel chờ, có chỗ cho `extent_count` extent.
        if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_FIEMAP as _, &mut map) } != 0 {
            break;
        }
        let n = (map.mapped_extents as usize).min(MAX_EXTENTS);
        if n == 0 {
            break;
        }
        out.extend(map.extents[..n].iter().map(|e| (e.logical, e.physical, e.length)));
        let last = map.extents[n - 1];
        if last.flags & FIEMAP_EXTENT_LAST != 0 || last.length == 0 {
            break;
        }
        start = last.logical + last.length;
    }
    out
}

/// Giữ được vài nghìn file mở cùng lúc (mặc định của dịch vụ là 1024).
fn raise_open_files_limit() {
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // An toàn: chỉ đọc / ghi struct của mình.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && lim.rlim_cur < lim.rlim_max {
            lim.rlim_cur = lim.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_position_follows_the_extent_holding_the_offset() {
        let extents = [(0, 1_000_000, 8192), (8192, 5_000_000, 4096)];
        assert_eq!(physical_at(&extents, 0), 1_000_000);
        assert_eq!(physical_at(&extents, 4096), 1_004_096);
        assert_eq!(physical_at(&extents, 9000), 5_000_808);
        assert_eq!(physical_at(&[], 0), u64::MAX);
    }

    #[test]
    fn batches_split_by_count_and_size() {
        let small: Vec<_> = (0..70).map(|i| (i, 0, 0, 4096)).collect();
        let sizes: Vec<usize> = batches(&small).iter().map(|b| b.len()).collect();
        assert_eq!(sizes, [32, 32, 6]);
        let big = vec![(0, 0, 0, 6 << 20), (1, 0, 0, 6 << 20), (2, 0, 0, 1)];
        let sizes: Vec<usize> = batches(&big).iter().map(|b| b.len()).collect();
        assert_eq!(sizes, [2, 1]);
    }
}
