//! Phím âm lượng / độ sáng: tính mức mới, và vẽ bảng mức (OSD) hiện một lúc ở giữa phía dưới màn
//! hình mỗi lần bấm.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use textrender::{Canvas, Renderer};

use crate::draw::{ACCENT, FG, Fonts, MUTED, RED, YELLOW};
use crate::panel::{BG, TRACK, volume_icon};

/// Cỡ bảng (pixel logic) và bo góc.
pub const WIDTH: f32 = 300.0;
pub const HEIGHT: f32 = 56.0;
pub const RADIUS: f32 = 16.0;
/// Cách mép dưới màn hình, khi không biết chiều cao màn hình.
pub const MARGIN_BOTTOM: i32 = 300;

const I_SUN: &str = "\u{f05a8}";
const I_MIC: &str = "\u{f130}";
const I_MIC_OFF: &str = "\u{f131}";
pub const I_PLAY: &str = "\u{f04b}";
pub const I_PAUSE: &str = "\u{f04c}";
pub const I_STOP: &str = "\u{f04d}";
pub const I_NEXT: &str = "\u{f051}";
pub const I_PREV: &str = "\u{f048}";
pub const I_FORWARD: &str = "\u{f04e}";
pub const I_BACKWARD: &str = "\u{f04a}";
const I_MUSIC: &str = "\u{f001}";

/// Âm lượng: bước mỗi lần bấm, theo phần trăm (KDE plasma-pa: VolumeStep mặc định 5, Shift 1).
pub const VOLUME_STEP: i32 = 5;
/// Độ sáng chia 20 nấc (KDE PowerDevil); đèn nền chỉ có ít mức thật (≤ 20) thì mỗi mức một nấc.
pub const BRIGHTNESS_STEPS: u64 = 20;

/// Bảng mức đang hiện.
#[derive(Clone, Debug, PartialEq)]
pub enum Osd {
    /// Âm lượng 0…1 (có thể quá 1 nếu đã khuếch đại ở chỗ khác).
    Volume { level: f32, muted: bool },
    Mic { muted: bool },
    Brightness { level: f32 },
    /// Phím phát nhạc: biểu tượng việc vừa làm (hoặc trạng thái phát/dừng), tên bài, ca sĩ · app.
    Media { icon: &'static str, title: String, subtitle: String },
    /// Máy không có thứ để chỉnh (không có loa, màn hình không chỉnh được độ sáng).
    Unavailable { icon: &'static str, text: &'static str },
}

impl Osd {
    pub fn no_audio() -> Self {
        Osd::Unavailable { icon: "\u{f075f}", text: "Không có âm thanh" }
    }

    pub fn no_mic() -> Self {
        Osd::Unavailable { icon: I_MIC_OFF, text: "Không có micro" }
    }

    pub fn no_backlight() -> Self {
        Osd::Unavailable { icon: I_SUN, text: "Không chỉnh được độ sáng" }
    }

    pub fn no_player() -> Self {
        Osd::Unavailable { icon: I_MUSIC, text: "Không có trình phát nhạc" }
    }
}

/// Âm lượng mới, như KDE: lấy mức hiện tại làm tròn tới 1%, cộng/trừ 5% (Shift: 1%), không
/// vượt 100%. Khác KDE một chỗ: đang khuếch đại quá 100% (đặt ở app khác) thì phím tăng giữ nguyên
/// và phím giảm giảm dần từ đó, thay vì kéo ngay về 100%.
pub fn next_volume(cur: f32, up: bool, fine: bool) -> f32 {
    if up && cur >= 1.0 {
        return cur;
    }
    let step = if fine { 1 } else { VOLUME_STEP };
    let now = (cur * 100.0).round() as i32;
    let pct = now + if up { step } else { -step };
    pct.clamp(0, now.max(100)) as f32 / 100.0
}

/// Độ sáng mới, như KDE PowerDevil. `max` là mức thật lớn nhất của đèn nền (0 nếu không biết).
///
/// - Bước thường: một nấc trong `BRIGHTNESS_STEPS` nấc, làm tròn về nấc (37% → 40% hoặc 35%).
/// - Shift: thêm/bớt 1% (ít nhất một mức thật), không làm tròn.
/// - Bước nào không đổi được mức thật (đèn nền ít mức) thì đi thêm một mức.
/// - Thấp nhất 0%: phần đặt độ sáng vẫn giữ ít nhất một mức thật, đèn nền không tắt hẳn.
pub fn next_brightness(cur: f32, max: u64, up: bool, fine: bool) -> f32 {
    let max = if max == 0 { 100 } else { max };
    let raw = (cur * max as f32).round() as i64;
    let mut new = if fine {
        let step = (max as f32 / 100.0).round().max(1.0) as i64;
        raw + if up { step } else { -step }
    } else {
        let steps = BRIGHTNESS_STEPS.min(max) as f32;
        // Sai số dấu phẩy động: 0.3 * 20 có thể ra 5.9999.
        let k = cur * steps;
        let k = if up { (k + 1e-3).floor() + 1.0 } else { (k - 1e-3).ceil() - 1.0 };
        (k.clamp(0.0, steps) / steps * max as f32).round() as i64
    };
    if new == raw {
        new += if up { 1 } else { -1 };
    }
    new.clamp(0, max as i64) as f32 / max as f32
}

/// Vẽ bảng ở tỉ lệ `k` (ảnh chưa bo góc; xem `panel::to_argb_rounded_r`).
pub fn draw(fonts: &mut Fonts, osd: &Osd, k: f32) -> Canvas {
    let mut c = Canvas::new((WIDTH * k).round() as u32, (HEIGHT * k).round() as u32, BG);
    let r = &mut fonts.regular;
    let cy = HEIGHT / 2.0;
    if let Osd::Media { icon, title, subtitle } = osd {
        centered(&mut c, r, icon, 18.0, 30.0, cy, FG, k);
        let max = WIDTH - 54.0 - 20.0;
        let lines = [(title.as_str(), 14.0, FG), (subtitle.as_str(), 12.0, MUTED)];
        let lines: Vec<_> = lines.into_iter().filter(|(t, ..)| !t.is_empty()).collect();
        let centers: &[f32] = if lines.len() == 2 { &[cy - 8.5, cy + 9.5] } else { &[cy] };
        for ((text, size, color), y) in lines.into_iter().zip(centers) {
            let text = fit(r, text, size, max, k);
            let base = baseline(r, size, *y, k);
            c.draw_text_with(r, &text, size * k, (54.0 * k).round(), (base * k).round(), color);
        }
        return c;
    }
    let (icon, level, muted, text): (&str, Option<f32>, bool, Option<String>) = match osd {
        // Tắt tiếng: chỉ chữ, không có thanh mức (như KDE).
        Osd::Volume { level, muted: true } => (volume_icon(*level, true), None, true, Some("Đã tắt tiếng".into())),
        Osd::Volume { level, muted: false } => (volume_icon(*level, false), Some(*level), false, None),
        Osd::Brightness { level } => (I_SUN, Some(*level), false, None),
        Osd::Mic { muted: true } => (I_MIC_OFF, None, true, Some("Đã tắt micro".into())),
        Osd::Mic { muted: false } => (I_MIC, None, false, Some("Đã bật micro".into())),
        Osd::Unavailable { icon, text } => (icon, None, true, Some((*text).into())),
        Osd::Media { .. } => unreachable!("vẽ ở trên"),
    };
    centered(&mut c, r, icon, 20.0, 30.0, cy, if muted { MUTED } else { FG }, k);
    match (level, text) {
        (Some(level), _) => {
            let (x0, x1) = (54.0, WIDTH - 64.0);
            c.fill_round_rect(x0 * k, (cy - 3.0) * k, (x1 - x0) * k, 6.0 * k, 3.0 * k, TRACK);
            let v = level.clamp(0.0, 1.0);
            if v > 0.0 {
                let w = ((x1 - x0) * v).max(6.0);
                c.fill_round_rect(x0 * k, (cy - 3.0) * k, w * k, 6.0 * k, 3.0 * k, ACCENT);
            }
            let pct = format!("{}%", (level * 100.0).round() as i32);
            // Quá 100% (khuếch đại): chữ cam, quá 125% chữ đỏ (như KDE).
            let color = if level > 1.25 + 1e-3 {
                RED
            } else if level > 1.0 + 1e-3 {
                YELLOW
            } else {
                FG
            };
            let w = r.measure(&pct, 14.0 * k) / k;
            let base = baseline(r, 14.0, cy, k);
            c.draw_text_with(r, &pct, 14.0 * k, ((WIDTH - 20.0 - w) * k).round(), (base * k).round(), color);
        }
        (None, Some(text)) => {
            let base = baseline(r, 14.0, cy, k);
            c.draw_text_with(r, &text, 14.0 * k, (54.0 * k).round(), (base * k).round(), FG);
        }
        (None, None) => {}
    }
    c
}

/// Cắt bớt chữ cho vừa `max` (pixel logic), thêm "…".
fn fit(r: &mut Renderer, text: &str, size: f32, max: f32, k: f32) -> String {
    if r.measure(text, size * k) / k <= max {
        return text.to_string();
    }
    let mut s: String = text.to_string();
    while s.pop().is_some() {
        let t = format!("{}…", s.trim_end());
        if r.measure(&t, size * k) / k <= max {
            return t;
        }
    }
    "…".into()
}

/// Đường chân chữ để chữ cỡ `size` nằm giữa quanh `cy` (pixel logic).
fn baseline(r: &Renderer, size: f32, cy: f32, k: f32) -> f32 {
    let lm = r.font().line_metrics(size * k);
    (cy * k + (lm.ascent - lm.descent) / 2.0) / k
}

#[allow(clippy::too_many_arguments)]
fn centered(c: &mut Canvas, r: &mut Renderer, s: &str, size: f32, cx: f32, cy: f32, color: textrender::Rgb, k: f32) {
    let w = r.measure(s, size * k) / k;
    let base = baseline(r, size, cy, k);
    c.draw_text_with(r, s, size * k, ((cx - w / 2.0) * k).round(), (base * k).round(), color);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn volume_steps_like_kde_and_stop_at_the_ends() {
        // Không làm tròn về bội số: 47% → 52% / 42% (KDE cộng 5 vào mức đã làm tròn tới 1%).
        assert!(close(next_volume(0.47, true, false), 0.52));
        assert!(close(next_volume(0.47, false, false), 0.42));
        assert!(close(next_volume(0.474, true, false), 0.52), "làm tròn mức hiện tại tới 1% trước");
        assert!(close(next_volume(0.47, true, true), 0.48));
        assert!(close(next_volume(0.98, true, false), 1.0));
        assert!(close(next_volume(1.0, true, false), 1.0));
        assert!(close(next_volume(0.03, false, false), 0.0));
        assert!(close(next_volume(0.0, false, false), 0.0));
        // Đã khuếch đại 130% ở app khác: phím tăng giữ nguyên, phím giảm giảm dần.
        assert!(close(next_volume(1.3, true, false), 1.3));
        assert!(close(next_volume(1.3, false, false), 1.25));
    }

    #[test]
    fn brightness_steps_like_powerdevil() {
        // Đèn nền nhiều mức: 20 nấc 5%, làm tròn về nấc.
        assert!(close(next_brightness(0.37, 255, true, false), 102.0 / 255.0), "8 nấc của 255 = 102");
        assert!(close(next_brightness(0.37, 1000, true, false), 0.40));
        assert!(close(next_brightness(0.37, 1000, false, false), 0.35));
        assert!(close(next_brightness(0.40, 1000, true, false), 0.45));
        assert!(close(next_brightness(0.30, 1000, false, false), 0.25), "0.3·20 không bị làm tròn sai");
        assert!(close(next_brightness(0.99, 1000, true, false), 1.0));
        assert!(close(next_brightness(1.0, 1000, true, false), 1.0));
        assert!(close(next_brightness(0.05, 1000, false, false), 0.0), "thấp nhất 0%, đèn nền vẫn sáng một mức");
        assert!(close(next_brightness(0.0, 1000, false, false), 0.0));
        // Shift: 1%, không làm tròn.
        assert!(close(next_brightness(0.37, 1000, true, true), 0.38));
        // Đèn nền chỉ có 7 mức: mỗi lần bấm đổi đúng một mức thật, không đứng yên.
        let mut v = 3.0 / 7.0;
        v = next_brightness(v, 7, true, false);
        assert!(close(v, 4.0 / 7.0));
        v = next_brightness(v, 7, false, false);
        assert!(close(v, 3.0 / 7.0));
        // Shift trên đèn nền ít mức vẫn đổi được một mức.
        assert!(close(next_brightness(3.0 / 7.0, 7, true, true), 4.0 / 7.0));
        // Không biết mức lớn nhất (chế độ thử): coi như 100.
        assert!(close(next_brightness(0.45, 0, true, false), 0.50));
    }
}
