//! TV cắt mép hình (overscan): nhiều TV phóng to hình vào từ HDMI vài phần trăm, mất thanh bar và
//! mép cửa sổ. TV ghi trong EDID (khối Video Capability của phần mở rộng CTA-861) cách nó quét hai
//! loại chế độ:
//! - chế độ "CE" (độ phân giải video chuẩn: 720p, 1080p, 4K…): thường bị cắt mép, hoặc tuỳ máy phát
//!   báo (driver i915 không cho chọn);
//! - chế độ "IT" (kiểu màn hình máy tính, như 1366×768): nhiều TV luôn hiện đủ, không cắt.
//!
//! TV báo luôn hiện đủ chế độ IT mà chế độ CE có thể bị cắt, và có chế độ IT cùng khuôn hình, không
//! nhỏ hơn chế độ đề nghị, thì dùng chế độ IT đó. Thường đó cũng là độ phân giải thật của tấm nền
//! (TV "HD ready" 1366×768 đề nghị 720p): hình vừa khít, chữ nét hơn.

use crate::domain::config::ModeInfo;

/// Cách TV quét một loại chế độ (2 bit trong khối Video Capability).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    /// Không ghi.
    NoData,
    /// Luôn cắt mép.
    Overscan,
    /// Luôn hiện đủ.
    Underscan,
    /// Tuỳ thiết lập của TV hoặc máy phát.
    Both,
}

impl Scan {
    fn from_bits(b: u8) -> Self {
        match b & 0b11 {
            1 => Self::Overscan,
            2 => Self::Underscan,
            3 => Self::Both,
            _ => Self::NoData,
        }
    }
}

/// Cách quét chế độ IT và chế độ CE TV báo trong EDID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoCapability {
    pub it: Scan,
    pub ce: Scan,
}

impl VideoCapability {
    /// Chế độ IT luôn hiện đủ, chế độ CE thì có thể bị cắt mép.
    pub fn underscans_only_it(self) -> bool {
        self.it == Scan::Underscan && self.ce != Scan::Underscan
    }
}

/// Khối Video Capability trong phần mở rộng CTA-861 của EDID. `None` nếu không có (màn hình máy
/// tính thường không có).
pub fn video_capability(edid: &[u8]) -> Option<VideoCapability> {
    let extensions = *edid.get(126)? as usize;
    for i in 1..=extensions {
        let Some(block) = edid.get(i * 128..(i + 1) * 128) else { break };
        // Phần mở rộng CTA-861: byte 2 là chỗ bắt đầu các mô tả thời gian, các khối dữ liệu nằm
        // từ byte 4 tới đó.
        if block[0] != 0x02 {
            continue;
        }
        let end = (block[2] as usize).min(127);
        let mut pos = 4;
        while pos < end {
            let (tag, len) = (block[pos] >> 5, (block[pos] & 0x1f) as usize);
            // Khối mở rộng (mã 7) số 0 là Video Capability.
            if tag == 7 && len >= 2 && pos + 2 < end && block[pos + 1] == 0x00 {
                let b = block[pos + 2];
                return Some(VideoCapability { ce: Scan::from_bits(b), it: Scan::from_bits(b >> 2) });
            }
            pos += 1 + len;
        }
    }
    None
}

/// Độ phân giải của các chế độ video chuẩn CTA-861 (chế độ CE). Chế độ cùng độ phân giải nhưng
/// khác thời gian quét cũng bị coi là CE, cho chắc.
const CE_SIZES: [(u16, u16); 15] = [
    (720, 480),
    (720, 576),
    (1440, 480),
    (1440, 576),
    (2880, 480),
    (2880, 576),
    (1280, 720),
    (1680, 720),
    (1920, 1080),
    (2560, 1080),
    (3840, 2160),
    (4096, 2160),
    (5120, 2160),
    (7680, 4320),
    (10240, 4320),
];

/// Chế độ IT để TV không cắt mép, nếu TV cần và có: chế độ đề nghị là chế độ CE, và có chế độ IT quét
/// liền, cùng khuôn hình (lệch dưới 1%), không hẹp hơn; lấy chế độ nhiều điểm ảnh nhất, rồi tần số cao
/// nhất.
pub fn underscanned_mode(modes: &[ModeInfo], cap: VideoCapability) -> Option<usize> {
    if !cap.underscans_only_it() {
        return None;
    }
    let preferred = modes.iter().find(|m| m.preferred).or(modes.first())?;
    if !CE_SIZES.contains(&(preferred.width, preferred.height)) {
        return None;
    }
    let aspect = |m: &ModeInfo| m.width as f64 / m.height.max(1) as f64;
    let target = aspect(preferred);
    modes
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            !m.interlaced
                && !CE_SIZES.contains(&(m.width, m.height))
                && m.width >= preferred.width
                && ((aspect(m) - target) / target).abs() < 0.01
        })
        .max_by_key(|(i, m)| (m.width as u32 * m.height as u32, m.refresh, std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(width: u16, height: u16, refresh: i32, preferred: bool) -> ModeInfo {
        ModeInfo { width, height, refresh, preferred, interlaced: false }
    }

    /// EDID tối thiểu: khối gốc báo một phần mở rộng, phần mở rộng CTA-861 có các khối dữ liệu `data`.
    fn edid_with(data: &[u8]) -> Vec<u8> {
        let mut e = vec![0u8; 256];
        e[..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
        e[126] = 1;
        e[128] = 0x02;
        e[129] = 3;
        e[130] = (4 + data.len()) as u8;
        e[132..132 + data.len()].copy_from_slice(data);
        e
    }

    #[test]
    fn reads_video_capability_block() {
        // Khối video (mã 2, 2 VIC), rồi Video Capability: IT luôn hiện đủ, CE tuỳ (0b0000_1011).
        let edid = edid_with(&[0x42, 0x13, 0x04, 0xe2, 0x00, 0x0b]);
        let cap = video_capability(&edid).unwrap();
        assert_eq!(cap, VideoCapability { it: Scan::Underscan, ce: Scan::Both });
        assert!(cap.underscans_only_it());
        assert_eq!(video_capability(&edid_with(&[0x42, 0x13, 0x04])), None, "không có khối");
        assert_eq!(video_capability(&edid[..128]), None, "thiếu phần mở rộng");
        assert_eq!(video_capability(&[]), None);
    }

    #[test]
    fn hd_ready_tv_gets_its_panel_resolution() {
        // TV Panasonic 32": đề nghị 720p (CE), có 1366×768 (IT) và 1080p (CE).
        let modes = [
            m(1280, 720, 50_000, true),
            m(1280, 720, 60_000, false),
            m(1920, 1080, 60_000, false),
            m(1280, 1024, 60_000, false),
            m(1366, 768, 59_790, false),
            m(1024, 768, 60_000, false),
        ];
        let tv = VideoCapability { it: Scan::Underscan, ce: Scan::Both };
        assert_eq!(underscanned_mode(&modes, tv), Some(4));
        // TV không báo, hay báo CE cũng hiện đủ: giữ cách chọn thường.
        assert_eq!(underscanned_mode(&modes, VideoCapability { it: Scan::NoData, ce: Scan::NoData }), None);
        assert_eq!(underscanned_mode(&modes, VideoCapability { it: Scan::Underscan, ce: Scan::Underscan }), None);
    }

    #[test]
    fn full_hd_tv_keeps_its_mode() {
        // Chỉ có chế độ CE cùng khuôn hình (1080p, 720p): không có gì để đổi.
        let modes = [m(1920, 1080, 60_000, true), m(1280, 720, 60_000, false), m(1024, 768, 60_000, false)];
        assert_eq!(underscanned_mode(&modes, VideoCapability { it: Scan::Underscan, ce: Scan::Overscan }), None);
        // Chế độ IT nhỏ hơn chế độ đề nghị thì không lấy.
        let small = [m(1920, 1080, 60_000, true), m(1600, 900, 60_000, false)];
        assert_eq!(underscanned_mode(&small, VideoCapability { it: Scan::Underscan, ce: Scan::Both }), None);
    }

    #[test]
    fn computer_monitor_keeps_its_mode() {
        // Màn hình máy tính đề nghị sẵn chế độ IT (2560×1440): để cách chọn thường lo.
        let modes = [m(2560, 1440, 59_950, true), m(2560, 1440, 100_000, false), m(3840, 2160, 30_000, false)];
        assert_eq!(underscanned_mode(&modes, VideoCapability { it: Scan::Underscan, ce: Scan::Both }), None);
    }

    /// Đọc EDID các màn hình đang cắm (sysfs) và in cách quét: `cargo test -p compositor -- --ignored tv_edid`.
    #[test]
    #[ignore]
    fn tv_edid_of_connected_screens() {
        for entry in std::fs::read_dir("/sys/class/drm").unwrap().flatten() {
            let Ok(edid) = std::fs::read(entry.path().join("edid")) else { continue };
            if !edid.is_empty() {
                eprintln!("{}: {:?}", entry.file_name().to_string_lossy(), video_capability(&edid));
            }
        }
    }
}
