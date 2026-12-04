//! Phím âm lượng / độ sáng: tính mức mới, và vẽ bảng mức (OSD) hiện một lúc ở giữa phía dưới màn
//! hình mỗi lần bấm.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use textrender::Canvas;
use ui_kit::Painter;
use ui_kit::palette::{accent, FG, MUTED, RED, SURFACE, TRACK, YELLOW};

use crate::ui::bar::Fonts;
use crate::ui::glyphs::{I_MIC, I_MIC_OFF, I_MUSIC, I_MUTED, I_SUN, volume_icon};

/// Cỡ bảng (pixel logic) và bo góc.
pub const WIDTH: f32 = 300.0;
pub const HEIGHT: f32 = 56.0;
pub const RADIUS: f32 = 16.0;
/// Cách mép dưới màn hình, khi không biết chiều cao màn hình.
pub const MARGIN_BOTTOM: i32 = 300;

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
        Osd::Unavailable { icon: I_MUTED, text: "No audio device" }
    }

    pub fn no_mic() -> Self {
        Osd::Unavailable { icon: I_MIC_OFF, text: "No microphone" }
    }

    pub fn no_backlight() -> Self {
        Osd::Unavailable { icon: I_SUN, text: "Brightness not adjustable" }
    }

    pub fn no_player() -> Self {
        Osd::Unavailable { icon: I_MUSIC, text: "No media player" }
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
    let mut c = Canvas::new((WIDTH * k).round() as u32, (HEIGHT * k).round() as u32, SURFACE);
    let mut p = Painter::new(&mut c, k);
    let r = &mut fonts.regular;
    let cy = HEIGHT / 2.0;
    if let Osd::Media { icon, title, subtitle } = osd {
        p.centered(r, icon, 18.0, 30.0, cy, FG);
        let max = WIDTH - 54.0 - 20.0;
        let lines = [(title.as_str(), 14.0, FG), (subtitle.as_str(), 12.0, MUTED)];
        let lines: Vec<_> = lines.into_iter().filter(|(t, ..)| !t.is_empty()).collect();
        let centers: &[f32] = if lines.len() == 2 { &[cy - 8.5, cy + 9.5] } else { &[cy] };
        for ((text, size, color), y) in lines.into_iter().zip(centers) {
            let text = p.fit_trimmed(r, text, size, max);
            p.text_mid(r, &text, size, 54.0, *y, color);
        }
        return c;
    }
    let (icon, level, muted, text): (&str, Option<f32>, bool, Option<String>) = match osd {
        // Tắt tiếng: chỉ chữ, không có thanh mức (như KDE).
        Osd::Volume { level, muted: true } => (volume_icon(*level, true), None, true, Some("Muted".into())),
        Osd::Volume { level, muted: false } => (volume_icon(*level, false), Some(*level), false, None),
        Osd::Brightness { level } => (I_SUN, Some(*level), false, None),
        Osd::Mic { muted: true } => (I_MIC_OFF, None, true, Some("Microphone muted".into())),
        Osd::Mic { muted: false } => (I_MIC, None, false, Some("Microphone on".into())),
        Osd::Unavailable { icon, text } => (icon, None, true, Some((*text).into())),
        Osd::Media { .. } => unreachable!("vẽ ở trên"),
    };
    p.centered(r, icon, 20.0, 30.0, cy, if muted { MUTED } else { FG });
    match (level, text) {
        (Some(level), _) => {
            let (x0, x1) = (54.0, WIDTH - 64.0);
            p.round_rect(x0, cy - 3.0, x1 - x0, 6.0, 3.0, TRACK);
            let v = level.clamp(0.0, 1.0);
            if v > 0.0 {
                let w = ((x1 - x0) * v).max(6.0);
                p.round_rect(x0, cy - 3.0, w, 6.0, 3.0, accent());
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
            p.right(r, &pct, 14.0, WIDTH - 20.0, cy, color);
        }
        (None, Some(text)) => {
            p.text_mid(r, &text, 14.0, 54.0, cy, FG);
        }
        (None, None) => {}
    }
    c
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
