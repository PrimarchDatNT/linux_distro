//! Trang Display của trung tâm điều khiển: các màn hình compositor báo (`ipc::OutputInfo`), gom chế
//! độ theo độ phân giải như System Settings → Display của KDE, bậc tỉ lệ, lệnh đổi.

use ipc::{OutputInfo, OutputMode};

/// Tỉ lệ nhỏ nhất, lớn nhất và mỗi bậc khi bấm − / + (như compositor).
pub const MIN_SCALE: f64 = 0.5;
pub const MAX_SCALE: f64 = 4.0;
pub const SCALE_STEP: f64 = 0.25;
/// Danh sách độ phân giải hiện tối đa chừng này dòng (lớn nhất trước; dòng đang dùng luôn có).
pub const MAX_RESOLUTIONS: usize = 10;

/// Một độ phân giải và các tần số quét màn hình nhận ở độ phân giải đó.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub width: i32,
    pub height: i32,
    /// Tần số (mHz), cao nhất trước, không trùng.
    pub rates: Vec<i32>,
    /// Màn hình đề nghị độ phân giải này.
    pub preferred: bool,
    pub current: bool,
    /// Lớn hơn hẳn (từ 20%) độ phân giải màn hình đề nghị, thường là độ phân giải thật của tấm nền:
    /// màn hình nhận rồi tự thu nhỏ, không nét hơn (TV 1080p nhận 4K). Chênh ít thì không tính: TV
    /// "HD ready" đề nghị 720p mà tấm nền là 1366×768.
    pub scaled: bool,
}

/// Các độ phân giải của `output`, lớn nhất trước. Nhiều quá thì chỉ giữ [`MAX_RESOLUTIONS`] dòng lớn
/// nhất, nhưng luôn có độ phân giải đang dùng và độ phân giải đề nghị.
pub fn resolutions(output: &OutputInfo) -> Vec<Resolution> {
    let mut list: Vec<Resolution> = Vec::new();
    for m in &output.modes {
        match list.iter_mut().find(|r| (r.width, r.height) == (m.width, m.height)) {
            Some(r) => {
                r.rates.push(m.refresh_mhz);
                r.preferred |= m.preferred;
                r.current |= m.current;
            }
            None => list.push(Resolution {
                width: m.width,
                height: m.height,
                rates: vec![m.refresh_mhz],
                preferred: m.preferred,
                current: m.current,
                scaled: false,
            }),
        }
    }
    if let Some(native) = output.modes.iter().find(|m| m.preferred).map(|m| (m.width, m.height)) {
        for r in &mut list {
            r.scaled = r.width as f64 >= native.0 as f64 * 1.2 || r.height as f64 >= native.1 as f64 * 1.2;
        }
    }
    for r in &mut list {
        r.rates.sort_unstable_by(|a, b| b.cmp(a));
        // 60.000 và 59.999 Hz là một với người dùng.
        r.rates.dedup_by(|a, b| (*a - *b).abs() < 5);
    }
    list.sort_by(|a, b| (b.width * b.height, b.width).cmp(&(a.width * a.height, a.width)));
    let mut kept: Vec<Resolution> = Vec::new();
    for r in list {
        if kept.len() < MAX_RESOLUTIONS || r.current || r.preferred {
            kept.push(r);
        }
    }
    kept
}

/// Tần số chọn được ở độ phân giải đang dùng, cao nhất trước.
pub fn current_rates(output: &OutputInfo) -> Vec<i32> {
    resolutions(output).into_iter().find(|r| (r.width, r.height) == (output.width, output.height)).map(|r| r.rates).unwrap_or_default()
}

/// Tần số `mhz` có phải tần số đang dùng không (lệch dưới 5 mHz).
pub fn is_current_rate(output: &OutputInfo, mhz: i32) -> bool {
    (output.refresh_mhz - mhz).abs() < 5
}

/// Chữ của một tần số: `60 Hz`, `59.94 Hz`.
pub fn rate_label(mhz: i32) -> String {
    let hz = mhz as f64 / 1000.0;
    if (hz - hz.round()).abs() < 0.005 { format!("{} Hz", hz.round() as i64) } else { format!("{hz:.2} Hz") }
}

/// Tỉ lệ kiểu phần trăm như KDE: `100%`, `150%`.
pub fn scale_label(scale: f64) -> String {
    format!("{}%", (scale * 100.0).round() as i64)
}

/// Tỉ lệ kế tiếp khi bấm + (`up`) hoặc −: về bậc [`SCALE_STEP`] gần nhất rồi đi một bậc.
pub fn step_scale(current: f64, up: bool) -> f64 {
    let steps = (current / SCALE_STEP).round();
    let next = if up { steps + 1.0 } else { steps - 1.0 };
    (next * SCALE_STEP).clamp(MIN_SCALE, MAX_SCALE)
}

/// Dòng tóm tắt trên ô Display: `3840×2160 · 30 Hz · 200%`; nhiều màn hình thì số màn hình.
pub fn summary(outputs: &[OutputInfo]) -> String {
    match outputs {
        [] => "No displays".into(),
        [o] => format!("{}×{} · {} · {}", o.width, o.height, rate_label(o.refresh_mhz), scale_label(o.scale)),
        many => format!("{} displays", many.len()),
    }
}

/// Tên hiện cho một màn hình: tên trong EDID, không có thì tên cổng.
pub fn title(output: &OutputInfo) -> &str {
    if output.label.is_empty() { &output.name } else { &output.label }
}

/// Chế độ gửi cho compositor (`ipc::Command::ConfigureOutput`): độ phân giải, kèm tần số nếu chọn.
pub fn mode_arg(width: i32, height: i32, mhz: Option<i32>) -> String {
    match mhz {
        Some(m) => format!("{width}x{height}@{:.3}", m as f64 / 1000.0),
        None => format!("{width}x{height}"),
    }
}

/// Màn hình mẫu cho ảnh xem trước: TV 4K (nhận 4K ở 30 Hz) đang chạy 1080p.
pub fn sample() -> Vec<OutputInfo> {
    let mode = |width, height, refresh_mhz, preferred, current| OutputMode { width, height, refresh_mhz, preferred, current };
    vec![OutputInfo {
        name: "HDMI-A-1".into(),
        label: "SMART TV".into(),
        width: 1920,
        height: 1080,
        refresh_mhz: 60_000,
        scale: 1.0,
        physical_mm: (1210, 680),
        modes: vec![
            mode(1920, 1080, 60_000, true, true),
            mode(1920, 1080, 59_940, false, false),
            mode(1920, 1080, 50_000, false, false),
            mode(3840, 2160, 30_000, false, false),
            mode(3840, 2160, 29_970, false, false),
            mode(1600, 900, 60_000, false, false),
            mode(1366, 768, 59_790, false, false),
            mode(1280, 720, 60_000, false, false),
            mode(1280, 720, 50_000, false, false),
            mode(1024, 768, 60_000, false, false),
        ],
        remembered: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_grouped_by_resolution() {
        let tv = &sample()[0];
        let list = resolutions(tv);
        assert_eq!((list[0].width, list[0].height), (3840, 2160), "lớn nhất trước");
        assert_eq!(list[0].rates, [30_000, 29_970]);
        let fhd = list.iter().find(|r| r.width == 1920).unwrap();
        assert!(fhd.current && fhd.preferred && !fhd.scaled);
        assert!(list[0].scaled, "TV 1080p nhận 4K rồi tự thu nhỏ");
        assert!(list.iter().filter(|r| r.width < 1920).all(|r| !r.scaled));
        // TV 720p "HD ready": 1366×768 là tấm nền thật, 1080p thì TV tự thu nhỏ.
        let mut hd = sample().remove(0);
        hd.modes = [(1280, 720, true), (1366, 768, false), (1920, 1080, false)]
            .map(|(width, height, preferred)| OutputMode { width, height, refresh_mhz: 60_000, preferred, current: false })
            .to_vec();
        let scaled: Vec<(i32, bool)> = resolutions(&hd).iter().map(|r| (r.width, r.scaled)).collect();
        assert_eq!(scaled, [(1920, true), (1366, false), (1280, false)]);
        assert_eq!(fhd.rates, [60_000, 59_940, 50_000]);
        assert_eq!(current_rates(tv), [60_000, 59_940, 50_000]);
        assert!(is_current_rate(tv, 60_000) && !is_current_rate(tv, 59_940));
    }

    #[test]
    fn long_lists_keep_current_and_preferred() {
        let mut o = sample().remove(0);
        o.modes = (0..20).map(|i| OutputMode { width: 2000 - i * 50, height: 1000, refresh_mhz: 60_000, preferred: false, current: false }).collect();
        o.modes.push(OutputMode { width: 640, height: 480, refresh_mhz: 60_000, preferred: false, current: true });
        let list = resolutions(&o);
        assert_eq!(list.len(), MAX_RESOLUTIONS + 1);
        assert!(list.last().unwrap().current);
    }

    #[test]
    fn labels_and_steps() {
        assert_eq!(rate_label(60_000), "60 Hz");
        assert_eq!(rate_label(59_940), "59.94 Hz");
        assert_eq!(rate_label(29_970), "29.97 Hz");
        assert_eq!(scale_label(1.25), "125%");
        assert_eq!(step_scale(1.0, true), 1.25);
        assert_eq!(step_scale(1.1, false), 0.75, "về bậc gần nhất rồi đi một bậc");
        assert_eq!(step_scale(0.5, false), 0.5);
        assert_eq!(step_scale(4.0, true), 4.0);
        assert_eq!(summary(&sample()), "1920×1080 · 60 Hz · 100%");
        assert_eq!(summary(&[]), "No displays");
        assert_eq!(mode_arg(3840, 2160, Some(29_970)), "3840x2160@29.970");
        assert_eq!(mode_arg(3840, 2160, None), "3840x2160");
    }
}
