#![cfg(target_os = "linux")]
//! Bàn phím và chuột: phím tắt của compositor, bấm chuột để chọn cửa sổ, kéo cửa sổ tự do ở
//! Desktop 3, còn lại gửi cho app.
//!
//! - `keys`: phím nào làm việc gì; `actions`: làm việc đó;
//! - `pointer`: chuột (khe giữa các ô, kéo cửa sổ); `grabs`: kéo / đổi cỡ cửa sổ tự do;
//! - `media`: phím âm lượng, độ sáng, phát nhạc.

pub mod actions;
pub mod grabs;
pub mod keys;
pub mod media;
pub mod pointer;


use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::input::keyboard::{FilterResult, keysyms};
use smithay::input::pointer::{AxisFrame, ButtonEvent};
use smithay::utils::SERIAL_COUNTER;

use platform::input::BTN_LEFT;


use crate::domain::input::Mod;
use crate::input::keys::{Action, KeyCombo, classify};
use crate::state::Comp;

impl Comp {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        self.wake_on_input(&event);
        self.note_activity();
        // Con trỏ di chuyển, nút trên thanh tiêu đề sáng lên, phím tắt đổi desktop…: vẽ lại.
        self.queue_redraw();
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let pressed = event.state() == KeyState::Pressed;
                // Bấm hay thả phím nào cũng làm phím âm lượng đang giữ thôi lặp (như niri).
                self.stop_media_repeat();
                let mod_key = self.mod_key;
                // Màn hình đăng nhập: chỉ đổi TTY và phím âm lượng / độ sáng, như lúc khoá.
                let locked = self.lock.active() || self.greeter;
                let keyboard = self.seat.get_keyboard().expect("bàn phím");
                let action = keyboard.input::<Action, _>(
                    self,
                    event.key_code(),
                    event.state(),
                    serial,
                    time,
                    |state, mods, handle| {
                        // Phím Super bấm rồi thả mà không kèm phím nào: mở menu ứng dụng (như KDE,
                        // GNOME). Phím vẫn gửi cho app bình thường.
                        let sym = handle.modified_sym().raw();
                        let is_super = sym == keysyms::KEY_Super_L || sym == keysyms::KEY_Super_R;
                        if pressed {
                            state.super_alone = is_super;
                        } else if is_super && std::mem::take(&mut state.super_alone) && !locked {
                            state.launcher_request = true;
                        }
                        let held = match mod_key {
                            Mod::Alt => mods.alt,
                            Mod::Super => mods.logo,
                        };
                        // Đã thả Alt (và phím chính) sau Alt+Tab: chốt cửa sổ vừa chọn.
                        if state.desks.switching() && !mods.alt && !held {
                            state.desks.finish_switch();
                        }
                        if !pressed {
                            return FilterResult::Forward;
                        }
                        let latin = handle.raw_latin_sym_or_raw_current_sym().map(|s| s.raw());
                        let combo = KeyCombo { sym, latin, shift: mods.shift, ctrl: mods.ctrl, alt: mods.alt, held };
                        let action = classify(&combo, locked);
                        // Màn hình đang tắt: phím vừa bấm chỉ bật lại màn hình (trừ phím âm lượng, phím
                        // nhạc), không gửi cho màn khoá.
                        if state.screens_off && crate::state::screen_power::key_wakes(action) {
                            return FilterResult::Intercept(Action::Wake);
                        }
                        match action {
                            Some(a) => FilterResult::Intercept(a),
                            None => FilterResult::Forward,
                        }
                    },
                );
                if std::mem::take(&mut self.launcher_request) {
                    self.send_toggle(ipc::BarSurface::Launcher);
                }
                // Đang kéo cửa sổ tự do mà nhấn / nhả Shift: đổi khung xem trước ngay, không chờ di chuột.
                if let (Some(id), Some(pointer)) = (self.moving, self.seat.get_pointer()) {
                    self.drag_preview(id, pointer.current_location());
                }
                if let Some(Action::Media(press)) = action {
                    self.media_key_pressed(press);
                } else if let Some(a) = action {
                    self.run_action(a);
                } else if self.lock.active() && pressed && !self.lock.owner_alive() {
                    // Chương trình khoá đã chết, màn hình vẫn che: bấm phím bất kỳ để mở lại nó (màn
                    // hình đăng nhập không có chương trình khoá).
                    self.spawn_locker();
                }
            }
            InputEvent::PointerMotion { event, .. } => {
                // Chuột thật (libinput) báo độ dời; cộng dồn và giữ trong phạm vi màn hình.
                let current = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
                let pos = self.clamp_to_outputs(current + event.delta());
                self.pointer_moved(pos, event.time_msec());
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let out = self.output_rect();
                let pos = event.position_transformed(out.size) + out.loc.to_f64();
                self.pointer_moved(pos, event.time_msec());
            }
            InputEvent::PointerButton { event, .. } => {
                // Super + chuột (kéo cửa sổ ở Desktop 3) thì thả Super không mở menu ứng dụng.
                self.super_alone = false;
                let pointer = self.seat.get_pointer().expect("chuột");
                let serial = SERIAL_COUNTER.next_serial();
                let state = event.state();
                // Bấm vào thanh bar: app vừa được bấm biểu tượng ở khay được đưa cửa sổ ra trước.
                if state == ButtonState::Pressed && self.top_layer_under(pointer.current_location()) {
                    self.bar_clicked_at = Some(std::time::Instant::now());
                }
                if event.button_code() == BTN_LEFT && self.divider_button(state) {
                    return; // cú bấm dành cho khe, không gửi cho app
                }
                // Thanh tiêu đề, nút, mép cửa sổ tự do. Không app nào đang nhận chuột ở đó, nên cú bấm
                // vẫn chuyển tiếp như thường (đi vào thao tác kéo nếu vừa bắt đầu kéo).
                let on_deco = match state {
                    ButtonState::Pressed => !pointer.is_grabbed() && self.deco_button(event.button_code(), state, serial),
                    ButtonState::Released => self.deco_button(event.button_code(), state, serial),
                };
                if on_deco {
                    pointer.button(self, &ButtonEvent { button: event.button_code(), state, serial, time: event.time_msec() });
                    pointer.frame(self);
                    return;
                }
                // Phím chính + kéo ở Desktop 3. Cú bấm vẫn đi qua thao tác kéo vừa bắt đầu (không
                // app nào nhận); thả nút thì thao tác kéo tự kết thúc.
                if state == ButtonState::Pressed
                    && !pointer.is_grabbed()
                    && !self.lock.active()
                    && self.start_mod_drag(event.button_code(), serial)
                {
                    pointer.button(self, &ButtonEvent { button: event.button_code(), state, serial, time: event.time_msec() });
                    pointer.frame(self);
                    return;
                }
                if state == ButtonState::Pressed && !pointer.is_grabbed() && !self.lock.active() {
                    // Bấm vào cửa sổ nào thì chọn cửa sổ đó (đổi ô đang chọn, chuyển bàn phím).
                    if let Some(id) = self.window_id_under(pointer.current_location()) {
                        if self.desks.focused() != Some(id) {
                            self.desks.focus(id);
                            self.arrange();
                        }
                    }
                }
                pointer.button(
                    self,
                    &ButtonEvent { button: event.button_code(), state, serial, time: event.time_msec() },
                );
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                // Super + lăn chuột cũng là dùng tổ hợp: thả Super không mở menu ứng dụng.
                self.super_alone = false;
                let source = event.source();
                let amount = |axis| {
                    event.amount(axis).unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0)
                };
                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    let value = amount(axis);
                    if value != 0.0 {
                        frame = frame.value(axis, value);
                        if let Some(discrete) = event.amount_v120(axis) {
                            frame = frame.v120(axis, discrete as i32);
                        }
                    }
                    if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                        frame = frame.stop(axis);
                    }
                }
                let pointer = self.seat.get_pointer().expect("chuột");
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}
