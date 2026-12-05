#![cfg(target_os = "linux")]
//! Tắt màn hình (nút ở thanh bar, `Super+Shift+L`, lệnh IPC `screen_off`): khoá màn hình trước,
//! khoá xong (mọi màn hình đã hiện màn khoá) mới tắt hẳn màn hình, kể cả đèn nền (DPMS off). Lúc tắt
//! compositor không vẽ gì.
//!
//! Bấm phím, rê hay bấm chuột, chạm bàn di, gập mở máy thì màn hình sáng lại, hiện màn khoá. Phím
//! bấm để đánh thức không gửi cho màn khoá (không gõ nhầm vào ô mật khẩu); riêng phím âm lượng và
//! phím trình phát nhạc chạy như thường mà không bật màn hình, để nghe nhạc lúc tắt màn hình vẫn chỉnh
//! được.

use std::time::{Duration, Instant};

use smithay::backend::input::{ButtonState, InputBackend, InputEvent, PointerButtonEvent};

use crate::input::keys::Action;
use crate::state::Comp;

/// Xin tắt màn hình mà chưa khoá xong trong chừng này thì thôi (không khoá được: thiếu chương trình
/// khoá…), để lần khoá sau không bất ngờ tắt màn hình.
const LOCK_WAIT: Duration = Duration::from_secs(10);

impl Comp {
    /// Khoá rồi tắt màn hình (xem đầu module).
    pub fn screen_off(&mut self) {
        if self.lock.locked() {
            self.set_screens_power(false);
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
            self.set_screens_power(false);
        }
    }

    /// Tắt (`false`) hay bật lại mọi màn hình.
    pub(crate) fn set_screens_power(&mut self, on: bool) {
        if self.screens_off != on {
            return;
        }
        self.screens_off = !on;
        eprintln!("{}", if on { "Bật lại màn hình." } else { "Tắt màn hình." });
        self.backend.set_screens_power(on);
    }

    /// Màn hình đang tắt mà có thao tác chuột, bàn di, gập mở máy: bật lại. Sự kiện vẫn đi tiếp như
    /// thường. Phím bấm xử lý riêng (`key_wakes`), vì cần biết phím nào.
    pub(crate) fn wake_on_input<I: InputBackend>(&mut self, event: &InputEvent<I>) {
        if !self.screens_off {
            return;
        }
        let wakes = match event {
            InputEvent::PointerMotion { .. }
            | InputEvent::PointerMotionAbsolute { .. }
            | InputEvent::PointerAxis { .. }
            | InputEvent::TouchDown { .. }
            | InputEvent::GestureSwipeBegin { .. }
            | InputEvent::GesturePinchBegin { .. }
            | InputEvent::GestureHoldBegin { .. }
            | InputEvent::SwitchToggle { .. } => true,
            InputEvent::PointerButton { event } => event.state() == ButtonState::Pressed,
            _ => false,
        };
        if wakes {
            self.set_screens_power(true);
        }
    }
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
}
