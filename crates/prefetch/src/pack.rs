//! Gói đọc trước: các file (và đoạn trong file) lần ghi đã thấy được đọc lúc vào phiên, chia theo giai
//! đoạn cần tới. Lưu dạng chữ, mỗi file một dòng:
//!
//! ```text
//! giai_đoạn  thiết_bị  inode  cỡ  mtime(giây.nano)  đoạn,đoạn,…(vị_trí+độ_dài)  đường_dẫn
//! ```
//!
//! cách nhau bằng tab; dòng bắt đầu bằng `#` là ghi chú. Đường dẫn có tab hay xuống dòng thì không ghi.
//! Gói dạng 1 (trước 0.42.0) chưa có giai đoạn màn hình đăng nhập: đọc vào thì giai đoạn lùi một bậc.

use std::path::PathBuf;

/// Số giai đoạn: file màn hình đăng nhập mở (`GREETER`: driver đồ hoạ, font… cần trước tiên), rồi
/// theo lúc mở lần đầu: tới 10 giây sau khi vào phiên (dịch vụ lúc khởi động, compositor, thanh bar,
/// app tự khởi động), 10–30 giây, 30 giây tới hết lúc ghi.
pub const PHASES: u8 = 4;
/// Giai đoạn của file do màn hình đăng nhập mở, trước khi người dùng vào phiên.
pub const GREETER: u8 = 0;
/// Hai đoạn đọc cách nhau ít hơn chừng này thì gộp làm một: đọc thừa một chút rẻ hơn một lần seek.
pub const MERGE_GAP: u64 = 128 * 1024;
const HEADER: &str = "# tre-prefetch 2";
/// Dạng 1: giai đoạn 0–2 theo thời gian, chưa có `GREETER`.
const HEADER_V1: &str = "# tre-prefetch 1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub phase: u8,
    pub dev: u64,
    pub ino: u64,
    /// Cỡ và lần sửa cuối lúc ghi: lúc đọc trước mà khác thì file đã đổi, bỏ qua.
    pub size: u64,
    pub mtime: (i64, u32),
    /// Các đoạn (vị trí, độ dài) tính bằng byte.
    pub ranges: Vec<(u64, u64)>,
    pub path: PathBuf,
}

impl Entry {
    pub fn bytes(&self) -> u64 {
        self.ranges.iter().map(|r| r.1).sum()
    }
}

/// Giai đoạn của file được mở lần đầu lúc `t` giây sau khi phiên bắt đầu (âm: trước đó), không phải
/// do màn hình đăng nhập mở.
pub fn phase(t: f64) -> u8 {
    if t < 10.0 {
        1
    } else if t < 30.0 {
        2
    } else {
        3
    }
}

/// Các đoạn của file đang nằm trong bộ nhớ đệm, từ kết quả `mincore` (mỗi byte một trang, bit thấp:
/// trang có trong bộ nhớ). Đoạn cách nhau dưới `gap` byte thì gộp; đoạn cuối không vượt quá `size`.
pub fn resident_ranges(pages: &[u8], page: u64, size: u64, gap: u64) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        if pages[i] & 1 == 0 {
            i += 1;
            continue;
        }
        let first = i;
        while i < pages.len() && pages[i] & 1 == 1 {
            i += 1;
        }
        let (start, end) = (first as u64 * page, (i as u64 * page).min(size));
        match out.last_mut() {
            Some((off, len)) if start - (*off + *len) < gap => *len = end - *off,
            _ => out.push((start, end - start)),
        }
    }
    out
}

/// Giữ các file đầu danh sách (đã xếp theo lúc cần tới) cho tới khi đủ `max` byte.
pub fn cap(entries: &mut Vec<Entry>, max: u64) {
    let n = fitting(entries, max);
    entries.truncate(n);
}

/// Bao nhiêu file đầu danh sách vừa trong `max` byte.
pub fn fitting(entries: &[Entry], max: u64) -> usize {
    let mut total = 0;
    entries
        .iter()
        .take_while(|e| {
            total += e.bytes();
            total <= max
        })
        .count()
}

pub fn to_text(entries: &[Entry], note: &str) -> String {
    let mut s = format!("{HEADER}\n# {note}\n");
    for e in entries {
        let Some(path) = e.path.to_str().filter(|p| !p.contains(['\t', '\n'])) else { continue };
        let ranges: Vec<String> = e.ranges.iter().map(|(o, l)| format!("{o}+{l}")).collect();
        s += &format!(
            "{}\t{}\t{}\t{}\t{}.{:09}\t{}\t{}\n",
            e.phase,
            e.dev,
            e.ino,
            e.size,
            e.mtime.0,
            e.mtime.1,
            ranges.join(","),
            path
        );
    }
    s
}

/// Đọc gói; dòng hỏng thì bỏ qua. `None` khi không phải gói của tre-prefetch.
pub fn parse(text: &str) -> Option<Vec<Entry>> {
    let shift = match text.lines().next() {
        Some(HEADER) => 0,
        Some(HEADER_V1) => 1,
        _ => return None,
    };
    let entries = text.lines().filter(|l| !l.starts_with('#')).filter_map(parse_line);
    Some(entries.filter(|e| e.phase + shift < PHASES).map(|e| Entry { phase: e.phase + shift, ..e }).collect())
}

fn parse_line(line: &str) -> Option<Entry> {
    let mut f = line.splitn(7, '\t');
    let phase = f.next()?.parse().ok().filter(|p| *p < PHASES)?;
    let dev = f.next()?.parse().ok()?;
    let ino = f.next()?.parse().ok()?;
    let size = f.next()?.parse().ok()?;
    let (secs, nanos) = f.next()?.split_once('.')?;
    let mtime = (secs.parse().ok()?, nanos.parse().ok()?);
    let ranges = f
        .next()?
        .split(',')
        .map(|r| {
            let (o, l) = r.split_once('+')?;
            Some((o.parse().ok()?, l.parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    let path = PathBuf::from(f.next().filter(|p| p.starts_with('/'))?);
    Some(Entry { phase, dev, ino, size, mtime, ranges, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(phase: u8, path: &str, ranges: Vec<(u64, u64)>) -> Entry {
        Entry { phase, dev: 2050, ino: 42, size: 1 << 20, mtime: (1_796_000_000, 123), ranges, path: path.into() }
    }

    #[test]
    fn phases_follow_time_after_login() {
        assert_eq!(phase(-20.0), 1, "trước khi vào phiên, không phải màn đăng nhập mở");
        assert_eq!(phase(9.9), 1);
        assert_eq!(phase(10.0), 2);
        assert_eq!(phase(45.0), 3);
        assert!(GREETER < phase(-20.0));
    }

    #[test]
    fn old_packs_move_one_phase_later() {
        let v1 = "# tre-prefetch 1\n# cũ\n0\t2050\t42\t1048576\t1796000000.000000123\t0+8192\t/usr/bin/tre\n2\t2050\t42\t1048576\t1796000000.000000123\t0+100\t/a\n";
        let phases: Vec<u8> = parse(v1).unwrap().iter().map(|e| e.phase).collect();
        assert_eq!(phases, [1, 3]);
    }

    #[test]
    fn resident_pages_become_merged_ranges() {
        let page = 4096;
        // trang 0-1, trang 3 (cách một trang: gộp), trang 100 (xa: đoạn riêng, cắt theo cỡ file)
        let mut pages = vec![0u8; 101];
        for i in [0, 1, 3, 100] {
            pages[i] = 1;
        }
        let size = 100 * page + 10;
        assert_eq!(resident_ranges(&pages, page, size, MERGE_GAP), vec![(0, 4 * page), (100 * page, 10)]);
        assert_eq!(resident_ranges(&pages, page, size, 0), vec![(0, 2 * page), (3 * page, page), (100 * page, 10)]);
        assert!(resident_ranges(&[0, 0], page, 2 * page, MERGE_GAP).is_empty());
    }

    #[test]
    fn text_round_trip_skips_odd_paths_and_bad_lines() {
        let entries = vec![entry(0, "/usr/bin/tre", vec![(0, 8192), (65536, 4096)]), entry(2, "/home/u/có dấu cách.txt", vec![(0, 100)])];
        let mut odd = entry(1, "/tmp/có\ttab", vec![(0, 1)]);
        odd.ino = 7;
        let text = to_text(&[entries.clone(), vec![odd]].concat(), "ghi thử");
        assert_eq!(parse(&text), Some(entries.clone()));
        let broken = format!("{text}x\ty\n9\t1\t1\t1\t1.0\t0+1\t/a\n");
        assert_eq!(parse(&broken), Some(entries));
        assert_eq!(parse("không phải gói\n"), None);
    }

    #[test]
    fn cap_keeps_the_earliest_files() {
        let mut entries = vec![entry(0, "/a", vec![(0, 600)]), entry(0, "/b", vec![(0, 300)]), entry(1, "/c", vec![(0, 200)])];
        assert_eq!(fitting(&entries, 899), 1);
        assert_eq!(fitting(&entries, 0), 0);
        cap(&mut entries, 1000);
        assert_eq!(entries.iter().map(|e| e.path.to_str().unwrap()).collect::<Vec<_>>(), ["/a", "/b"]);
    }
}
