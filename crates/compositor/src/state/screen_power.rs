#![cfg(target_os = "linux")]
//! Tắt màn hình (nút ở thanh bar, `Super+Shift+L`, lệnh IPC `screen_off`): khoá màn hình trước,
//! khoá xong (mọi màn hình đã hiện màn khoá) mới tắt hẳn màn hình, kể cả đèn nền (DPMS off). Lúc tắt
//! compositor không vẽ gì.
//!
//! Bấm phím, rê hay bấm chuột, chạm bàn di, gập mở máy thì màn hình sáng lại, hiện màn khoá. Phím
//! bấm để đánh thức không gửi cho màn khoá (không gõ nhầm vào ô mật khẩu); riêng phím âm lượng và
//! phím trình phát nhạc chạy như thường mà không bật màn hình, để nghe nhạc lúc tắt màn hình vẫn chỉnh
//! được. Chuột, bàn di chỉ đánh thức sau [`POINTER_GRACE`] kể từ lúc tắt.

use std::time::{Duration, Instant};

use smithay::backend::input::{ButtonState, InputBackend, InputEvent, PointerButtonEvent};

use crate::input::keys::Action;
use crate::state::Comp;

/// Xin tắt màn hình mà chưa khoá xong trong chừng này thì thôi (không khoá được: thiếu chương trình
/// khoá…), để lần khoá sau không bất ngờ tắt màn hình.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// Chuột, bàn di không đánh thức trong chừng này sau khi tắt màn hình: bấm nút trên thanh bar bằng
/// bàn di thì lúc nhấc ngón tay bàn di còn báo chuyển động, đủ làm màn hình vừa tắt sáng lại ngay
/// (đã gặp trên lapHP). Phím bấm, gập mở máy thì đánh thức ngay.
const POINTER_GRACE: Duration = Duration::from_secs(2);

impl Comp {
    /// Khoá rồi tắt màn hình (xem đầu module).
    pub fn screen_off(&mut self) {
        if self.lock.locked() {
            self.turn_screens_off();
            return;
        }
        self.screen_off_requested = Some(Instant::now());
        if !self.lock.active() {
            self.spawn_locker();
        }
    }

    /// Khoá vừa xong: đang xin tắt màn hình thì tắt.
    pub(crate) fn screen_off_after_lock(&mut self) {
        if self.screen_off_requested.take().is_some_and(|t| t.elapsed() < LOCK_WAIT) {
            self.turn_screens_off();
        }
    }

    fn turn_screens_off(&mut self) {
        if self.screens_off {
            return;
        }
        self.screens_off = true;
        self.screens_off_at = Instant::now();
        eprintln!("Tắt màn hình.");
        self.backend.set_screens_power(false);
    }

    /// Bật lại mọi màn hình; `why`: thao tác nào làm sáng lại (ghi log).
    pub(crate) fn wake_screens(&mut self, why: &str) {
        if !self.screens_off {
            return;
        }
        self.screens_off = false;
        eprintln!("Bật lại màn hình ({why}, sau {:.1} giây).", self.screens_off_at.elapsed().as_secs_f32());
        self.backend.set_screens_power(true);
    }

    /// Màn hình đang tắt mà có thao tác chuột, bàn di, gập mở máy: bật lại. Sự kiện vẫn đi tiếp như
    /// thường. Phím bấm xử lý riêng (`key_wakes`), vì cần biết phím nào.
    pub(crate) fn wake_on_input<I: InputBackend>(&mut self, event: &InputEvent<I>) {
        if !self.screens_off {
            return;
        }
        let why = match event {
            InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. } => "rê chuột",
            InputEvent::PointerAxis { .. } => "cuộn",
            InputEvent::PointerButton { event } if event.state() == ButtonState::Pressed => "bấm chuột",
            InputEvent::TouchDown { .. } => "chạm màn hình",
            InputEvent::GestureSwipeBegin { .. } | InputEvent::GesturePinchBegin { .. } | InputEvent::GestureHoldBegin { .. } => {
                "vuốt bàn di"
            }
            InputEvent::SwitchToggle { .. } => "gập mở máy",
            _ => return,
        };
        let pointer = !matches!(event, InputEvent::SwitchToggle { .. });
        if !pointer_ignored(pointer, self.screens_off_at.elapsed()) {
            self.wake_screens(why);
        }
    }
}

/// Thao tác chuột, bàn di (`pointer`) chưa được đánh thức: màn hình mới tắt `since_off`.
fn pointer_ignored(pointer: bool, since_off: Duration) -> bool {
    pointer && since_off < POINTER_GRACE
}

/// Phím vừa bấm (compositor hiểu là `action`) lúc màn hình tắt có bật lại màn hình không: mọi phím,
/// trừ phím âm lượng và phím trình phát nhạc. Phím độ sáng thì bật.
pub fn key_wakes(action: Option<Action>) -> bool {
    match action {
        Some(Action::Media(press)) => matches!(press.key, ipc::MediaKey::BrightnessUp | ipc::MediaKey::BrightnessDown),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_and_player_keys_leave_the_screen_off() {
        let media = |key| Some(Action::Media(ipc::KeyPress { key, fine: false }));
        assert!(!key_wakes(media(ipc::MediaKey::VolumeUp)));
        assert!(!key_wakes(media(ipc::MediaKey::PlayPause)));
        assert!(!key_wakes(media(ipc::MediaKey::Next)));
        assert!(key_wakes(media(ipc::MediaKey::BrightnessUp)));
        assert!(key_wakes(None), "phím thường (gõ mật khẩu)");
        assert!(key_wakes(Some(Action::ScreenOff)));
    }

    #[test]
    fn touchpad_settling_after_the_click_does_not_wake() {
        assert!(pointer_ignored(true, Duration::from_millis(300)), "nhấc ngón tay khỏi bàn di sau cú bấm");
        assert!(!pointer_ignored(true, Duration::from_secs(3)));
        assert!(!pointer_ignored(false, Duration::ZERO), "gập mở máy thì bật ngay");
    }
}
