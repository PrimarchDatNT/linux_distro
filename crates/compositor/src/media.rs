#![cfg(target_os = "linux")]
//! Phím âm lượng, độ sáng và phát nhạc trên bàn phím.
//!
//! Compositor chỉ nhận phím rồi chuyển cho thanh bar qua IPC; bar lo đổi âm lượng (wpctl), độ sáng
//! (logind), điều khiển trình phát nhạc (MPRIS) và hiện bảng mức (OSD), vì bar đã có sẵn những việc
//! đó cho trung tâm điều khiển.
//!
//! - Không cần giữ phím chính; giữ Shift thì bước nhỏ.
//! - Dùng được cả khi đang khoá màn hình (như niri với `allow-when-locked`, và KDE).
//! - Giữ phím tăng/giảm thì lặp lại theo nhịp lặp phím của bàn phím, bấm hay thả phím nào cũng
//!   thôi lặp (như niri, src/input/mod.rs); bật/tắt tiếng thì không lặp.

use std::time::{Duration, Instant};

use ipc::{KeyPress, MediaKey};
use smithay::input::keyboard::keysyms;
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::state::{Comp, REPEAT_DELAY_MS, REPEAT_RATE};

/// Lặp lâu quá thì thôi, phòng khi mất sự kiện thả phím (ví dụ chuyển TTY lúc đang giữ).
const MAX_REPEAT: Duration = Duration::from_secs(10);

/// Phím âm lượng / độ sáng ứng với keysym, nếu có.
pub fn media_key(sym: u32) -> Option<MediaKey> {
    Some(match sym {
        keysyms::KEY_XF86AudioRaiseVolume => MediaKey::VolumeUp,
        keysyms::KEY_XF86AudioLowerVolume => MediaKey::VolumeDown,
        keysyms::KEY_XF86AudioMute => MediaKey::Mute,
        keysyms::KEY_XF86AudioMicMute => MediaKey::MicMute,
        keysyms::KEY_XF86MonBrightnessUp => MediaKey::BrightnessUp,
        keysyms::KEY_XF86MonBrightnessDown => MediaKey::BrightnessDown,
        keysyms::KEY_XF86AudioPlay => MediaKey::PlayPause,
        keysyms::KEY_XF86AudioPause => MediaKey::Pause,
        keysyms::KEY_XF86AudioStop => MediaKey::Stop,
        keysyms::KEY_XF86AudioNext => MediaKey::Next,
        keysyms::KEY_XF86AudioPrev => MediaKey::Previous,
        keysyms::KEY_XF86AudioForward => MediaKey::SeekForward,
        keysyms::KEY_XF86AudioRewind => MediaKey::SeekBackward,
        _ => return None,
    })
}

/// Phím đang được giữ và lặp lại.
pub struct Repeat {
    token: RegistrationToken,
}

impl Comp {
    /// Vừa bấm một phím âm lượng / độ sáng.
    pub fn media_key_pressed(&mut self, press: KeyPress) {
        self.stop_media_repeat();
        self.send_key(press);
        if !press.key.repeats() {
            return;
        }
        let started = Instant::now();
        let every = Duration::from_millis(1000 / REPEAT_RATE);
        let timer = Timer::from_duration(Duration::from_millis(REPEAT_DELAY_MS));
        let token = self.loop_handle.insert_source(timer, move |_, _, data| {
            if started.elapsed() > MAX_REPEAT {
                data.state.media_repeat = None;
                return TimeoutAction::Drop;
            }
            data.state.send_key(press);
            TimeoutAction::ToDuration(every)
        });
        if let Ok(token) = token {
            self.media_repeat = Some(Repeat { token });
        }
    }

    pub fn stop_media_repeat(&mut self) {
        if let Some(r) = self.media_repeat.take() {
            self.loop_handle.remove(r.token);
        }
    }
}
