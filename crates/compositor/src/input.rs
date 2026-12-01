#![cfg(target_os = "linux")]
//! Bàn phím và chuột: phím tắt của compositor, bấm chuột để chọn cửa sổ, kéo cửa sổ tự do ở
//! Desktop 3, còn lại gửi cho app.

use std::time::{Duration, Instant};

use layout::{Dir, Direction, Policy};
use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::backend::session::Session;
use smithay::input::keyboard::{FilterResult, Keysym, keysyms};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::desks::{Desk, tile_area};
use crate::grabs::Edges;
use crate::output::ScaleStep;
use crate::state::{Comp, Mod};

/// Việc compositor làm khi bấm phím tắt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Desk(Desk),
    Terminal,
    Close,
    /// Chuyển cửa sổ đang chọn sang desktop kế tiếp (1 → 2 → 3 → 1).
    Move,
    /// Chuyển cửa sổ đang chọn sang một desktop.
    MoveTo(Desk),
    /// Desktop 3: xếp cửa sổ đang chọn vào nửa / một phần tư màn hình, phóng to, thôi xếp.
    Snap(Direction),
    Arrow(Direction),
    /// Alt+Tab (`1`) / Alt+Shift+Tab (`-1`): cửa sổ dùng gần nhất trên desktop đang xem.
    Switch(isize),
    Equalize,
    TogglePolicy,
    /// Khoá màn hình.
    Lock,
    /// Đổi tỉ lệ của màn hình đang có con trỏ.
    Scale(ScaleStep),
    Quit,
    /// Ctrl+Alt+F1…F12: chuyển sang TTY khác (chỉ khi chạy trên phần cứng).
    VtSwitch(i32),
    /// Phím âm lượng / độ sáng: chuyển cho thanh bar (xem media.rs).
    Media(ipc::KeyPress),
    /// Mở / đóng menu ứng dụng của thanh bar.
    Launcher,
    /// Chụp màn hình: chạy Spectacle với các tham số này (xem screenshot.rs).
    Screenshot(&'static [&'static str]),
}

/// Phím tắt, khi đang giữ phím chính (Alt hoặc Super):
///
/// | Phím | Việc |
/// |---|---|
/// | `1` `2` `3` | Chuyển Desktop 1 / 2 / 3 |
/// | `Shift+1` `Shift+2` `Shift+3` | Chuyển cửa sổ đang chọn sang Desktop 1 / 2 / 3 |
/// | `Space` | Mở / đóng menu ứng dụng (tìm app) |
/// | `Enter` | Mở terminal |
/// | `W` hoặc `Q` | Đóng cửa sổ đang chọn |
/// | `M` | Chuyển cửa sổ sang desktop kế tiếp (1 → 2 → 3 → 1) |
/// | Mũi tên | Desktop 1: tab trước/sau. Desktop 2: chuyển ô. Desktop 3: cửa sổ trước/sau |
/// | `Shift+mũi tên` | Desktop 3: xếp cửa sổ nửa trái/phải, phóng to, ghép thành một phần tư |
/// | `R` | Chia đều các ô |
/// | `P` | Đổi kiểu chia: thông minh / cột chính + phụ |
/// | `L` | Khoá màn hình |
/// | `Ctrl+=` `Ctrl+-` `Ctrl+0` | Phóng to / thu nhỏ / về tỉ lệ mặc định (màn hình có con trỏ) |
/// | `Shift+E` | Thoát compositor |
/// | `Shift+S` | Chụp một vùng màn hình (Spectacle) |
/// | `Print` | Chụp cửa sổ đang chọn (Spectacle) |
///
/// Không cần phím chính: `Print` mở Spectacle, `Shift+Print` chụp cả màn hình (như KDE).
///
/// `Alt+Tab` chuyển sang cửa sổ dùng gần nhất trên desktop đang xem (cả khi phím chính là Super;
/// khi đó `Super+Tab` cũng được). Giữ Alt bấm Tab tiếp để lùi xa hơn, thêm Shift để đi ngược lại.
///
/// `Ctrl+Alt+T` mở terminal, không cần phím chính. Phím âm lượng / độ sáng trên bàn phím không cần
/// phím chính và chạy cả khi khoá màn hình: xem media.rs.
fn binding(sym: Option<Keysym>, shift: bool, ctrl: bool) -> Option<Action> {
    let sym = sym?.raw();
    if ctrl {
        return Some(match sym {
            keysyms::KEY_equal | keysyms::KEY_plus | keysyms::KEY_KP_Add => Action::Scale(ScaleStep::Up),
            keysyms::KEY_minus | keysyms::KEY_KP_Subtract => Action::Scale(ScaleStep::Down),
            keysyms::KEY_0 | keysyms::KEY_KP_0 => Action::Scale(ScaleStep::Reset),
            _ => return None,
        });
    }
    Some(match sym {
        keysyms::KEY_1 if shift => Action::MoveTo(Desk::One),
        keysyms::KEY_2 if shift => Action::MoveTo(Desk::Two),
        keysyms::KEY_3 if shift => Action::MoveTo(Desk::Three),
        keysyms::KEY_1 => Action::Desk(Desk::One),
        keysyms::KEY_2 => Action::Desk(Desk::Two),
        keysyms::KEY_3 => Action::Desk(Desk::Three),
        keysyms::KEY_Return => Action::Terminal,
        keysyms::KEY_space => Action::Launcher,
        keysyms::KEY_w | keysyms::KEY_q => Action::Close,
        keysyms::KEY_m => Action::Move,
        keysyms::KEY_r => Action::Equalize,
        keysyms::KEY_p => Action::TogglePolicy,
        keysyms::KEY_l => Action::Lock,
        keysyms::KEY_e if shift => Action::Quit,
        keysyms::KEY_s if shift => Action::Screenshot(&["-r"]),
        keysyms::KEY_Left if shift => Action::Snap(Direction::Left),
        keysyms::KEY_Right if shift => Action::Snap(Direction::Right),
        keysyms::KEY_Up if shift => Action::Snap(Direction::Up),
        keysyms::KEY_Down if shift => Action::Snap(Direction::Down),
        keysyms::KEY_Left => Action::Arrow(Direction::Left),
        keysyms::KEY_Right => Action::Arrow(Direction::Right),
        keysyms::KEY_Up => Action::Arrow(Direction::Up),
        keysyms::KEY_Down => Action::Arrow(Direction::Down),
        _ => return None,
    })
}

/// Mở Spectacle (trình chụp màn hình của KDE) với tham số `args` (`-r` vùng, `-f` cả màn hình,
/// `-a` cửa sổ đang chọn). Spectacle chụp qua dịch vụ D-Bus của compositor (screenshot.rs).
fn spawn_spectacle(args: &[&str]) {
    if !crate::apps::program_exists("spectacle") {
        eprintln!("Chưa cài spectacle (trình chụp màn hình của KDE): sudo pacman -S spectacle");
        return;
    }
    if let Err(e) = crate::children::spawn(std::process::Command::new("spectacle").args(args)) {
        eprintln!("Không mở được spectacle: {e}");
    }
}

/// Mở terminal: `terminal =` trong cấu hình (`configured`), biến `TERMINAL`, terminal mặc định của
/// KDE, rồi konsole, ghostty, foot, alacritty… (xem apps.rs). Lệnh có thể kèm tham số.
pub fn spawn_terminal(configured: Option<&str>) {
    spawn_terminal_with(configured, &[]);
}

/// Mở terminal (như `spawn_terminal`) với thêm tham số `extra`, ví dụ `-e sh -c lệnh` để chạy một
/// app dòng lệnh. Trả về `false` nếu không mở được terminal nào.
pub fn spawn_terminal_with(configured: Option<&str>, extra: &[&str]) -> bool {
    let kde = crate::config::dir()
        .and_then(|d| d.parent().map(|c| c.join("kdeglobals")))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| crate::apps::kde_terminal(&t));
    let env = std::env::var("TERMINAL").ok();
    for cand in crate::apps::terminal_candidates(configured, env.as_deref(), kde.as_deref()) {
        let Some((prog, args)) = crate::apps::terminal_command(&cand) else { continue };
        if !crate::apps::program_exists(&prog) {
            continue;
        }
        if crate::children::spawn(std::process::Command::new(&prog).args(&args).args(extra)).is_ok() {
            return true;
        }
    }
    eprintln!("Không mở được terminal nào. Đặt `terminal = …` trong cấu hình hoặc cài konsole.");
    false
}

/// Nút chuột trái và phải (BTN_LEFT, BTN_RIGHT trong linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// Hai lần bấm khe cách nhau dưới chừng này thì tính là bấm đúp.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

impl Comp {
    /// Con trỏ di chuyển tới `pos`. Đang kéo khe thì đổi tỉ lệ ngay; con trỏ trên khe thì app
    /// bên dưới không nhận chuột (để con trỏ hiện hình co giãn).
    fn pointer_moved(&mut self, pos: Point<f64, Logical>, time: u32) {
        let under = if self.lock.active() {
            self.surface_under(pos)
        } else if let Some(drag) = self.drag {
            let along = match drag.dir {
                Dir::Row => pos.x,
                Dir::Col => pos.y,
            } as f32;
            let area = tile_area(self.usable_rect(), self.desks.tree.params.gap as i32);
            self.desks.tree.drag_divider(drag.split, drag.index, along, area);
            self.arrange();
            None
        } else {
            // Menu đang mở (giữ chuột) thì khe và thanh tiêu đề không nhận chuột: bấm ra ngoài là
            // để đóng menu.
            let grabbed = self.seat.get_pointer().is_some_and(|p| p.is_grabbed());
            self.hover_divider = if grabbed { None } else { self.divider_at(pos) };
            self.decor.hover = if grabbed { None } else { self.deco_at(pos) };
            if self.hover_divider.is_some() || self.decor.hover.is_some() { None } else { self.surface_under(pos) }
        };
        // Chuột không nằm trên app nào (nền, khe, thanh tiêu đề, đang kéo): dùng hình con trỏ của
        // compositor, không giữ hình app đặt lần trước (ví dụ con trỏ chữ I).
        if under.is_none() || self.grab_cursor.is_some() {
            self.cursor_status = CursorImageStatus::default_named();
        }
        self.update_cursor();
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.seat.get_pointer().expect("chuột");
        pointer.motion(self, under, &MotionEvent { location: pos, serial, time });
        pointer.frame(self);
    }

    /// Gửi lại vị trí con trỏ hiện tại, để bề mặt dưới con trỏ (và hình con trỏ) được cập nhật
    /// sau khi cảnh thay đổi mà chuột không động đậy (khoá, mở khoá).
    pub fn refresh_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let time = self.start_time.elapsed().as_millis() as u32;
        self.pointer_moved(pointer.current_location(), time);
    }

    /// Nút trái được bấm hoặc thả. Trả về `true` nếu compositor dùng cú bấm này cho khe:
    /// bấm để bắt đầu kéo, bấm đúp để chia đều hai ô, thả để kết thúc kéo.
    fn divider_button(&mut self, state: ButtonState) -> bool {
        if self.lock.active() {
            return false;
        }
        match state {
            ButtonState::Pressed => {
                let Some(divider) = self.hover_divider else { return false };
                let now = Instant::now();
                let double = self
                    .last_divider_click
                    .is_some_and(|(d, at)| d == divider && now.duration_since(at) < DOUBLE_CLICK);
                if double {
                    self.desks.tree.equalize_pair(divider.split, divider.index);
                    self.last_divider_click = None;
                    self.arrange();
                } else {
                    self.drag = Some(divider);
                    self.last_divider_click = Some((divider, now));
                }
                self.swallow_release = true;
                self.update_cursor();
                true
            }
            ButtonState::Released => {
                if !self.swallow_release {
                    return false;
                }
                self.swallow_release = false;
                self.drag = None;
                self.update_cursor();
                true
            }
        }
    }

    pub fn run_action(&mut self, action: Action) {
        let out = self.usable_rect();
        match action {
            Action::Desk(d) => self.desks.desk = d,
            Action::Terminal => spawn_terminal(self.config.terminal.as_deref()),
            Action::Screenshot(args) => spawn_spectacle(args),
            Action::Close => {
                // Chỉ xin app đóng; cửa sổ bị bỏ khỏi bố cục khi app thật sự huỷ nó.
                if let Some(t) = self.desks.focused().and_then(|id| self.desks.window(id)).and_then(|w| w.toplevel()) {
                    t.send_close();
                }
            }
            Action::Move => {
                if let Some(id) = self.desks.focused() {
                    let next = self.desks.desk_of(id).unwrap_or(self.desks.desk).next();
                    self.move_window(id, next);
                }
            }
            Action::MoveTo(desk) => {
                if let Some(id) = self.desks.focused() {
                    self.move_window(id, desk);
                }
            }
            Action::Snap(dir) => {
                if let Some(id) = self.desks.focused().filter(|&id| self.desks.is_floating(id)) {
                    if let Some(f) = self.desks.float_of_mut(id) {
                        let next = layout::Snap::step(f.snap(id), dir);
                        f.set_snap(id, next, crate::desks::float_area(out));
                    }
                }
            }
            Action::Arrow(dir) => self.desks.arrow(dir, out),
            Action::Switch(step) => self.desks.switch(step),
            Action::Equalize => self.desks.tree.equalize(),
            Action::TogglePolicy => {
                self.desks.policy = match self.desks.policy {
                    Policy::Smart => Policy::MasterStack,
                    Policy::MasterStack => Policy::Smart,
                };
            }
            Action::Lock => {
                self.spawn_locker();
                return;
            }
            Action::Scale(step) => {
                self.change_scale(step); // tự xếp lại mọi thứ
                return;
            }
            Action::Quit => self.loop_signal.stop(),
            Action::VtSwitch(vt) => {
                if let Some(udev) = self.udev.as_mut() {
                    if let Err(e) = udev.session.change_vt(vt) {
                        eprintln!("Không chuyển được sang TTY {vt}: {e}");
                    }
                }
                return;
            }
            Action::Media(press) => {
                self.send_key(press);
                return;
            }
            Action::Launcher => {
                self.send_toggle(ipc::BarSurface::Launcher);
                return;
            }
        }
        self.arrange();
    }

    /// Đang giữ phím chính (Alt hoặc Super).
    fn mod_held(&self) -> bool {
        let Some(keyboard) = self.seat.get_keyboard() else { return false };
        let mods = keyboard.modifier_state();
        match self.mod_key {
            Mod::Alt => mods.alt,
            Mod::Super => mods.logo,
        }
    }

    /// Cửa sổ tự do (Desktop 3, lớp nổi): phím chính + chuột trái để di chuyển, + chuột phải để
    /// đổi cỡ từ góc/mép gần nhất. Trả về `true` nếu đã bắt đầu kéo.
    fn start_mod_drag(&mut self, button: u32, serial: smithay::utils::Serial) -> bool {
        if !(button == BTN_LEFT || button == BTN_RIGHT) || !self.mod_held() {
            return false;
        }
        let Some(pointer) = self.seat.get_pointer() else { return false };
        let Some(id) = self.window_id_under(pointer.current_location()) else { return false };
        if !self.desks.is_floating(id) {
            return false;
        }
        let Some(start) = self.own_grab_start(button) else { return false };
        if button == BTN_LEFT {
            self.start_move(id, start, serial);
        } else {
            let Some(f) = self.desks.float_of(id) else { return false };
            let Some(geo) = f.geo(id) else { return false };
            if f.is_maximized(id) {
                return false;
            }
            let edges = Edges::nearest(geo, start.location);
            self.start_resize(id, edges, start, serial);
        }
        pointer.is_grabbed()
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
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
                let locked = self.lock.active();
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
                        // Ctrl+Alt+F1…F12 cho ra các keysym XF86Switch_VT_1…12.
                        if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&sym) {
                            return FilterResult::Intercept(Action::VtSwitch(
                                (sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32,
                            ));
                        }
                        // Phím âm lượng / độ sáng: chạy cả khi đang khoá, không cần phím chính.
                        if let Some(key) = crate::media::media_key(sym) {
                            return FilterResult::Intercept(Action::Media(ipc::KeyPress { key, fine: mods.shift }));
                        }
                        // Đang khoá: mọi phím khác chỉ đến chương trình khoá, phím tắt không chạy.
                        if locked {
                            return FilterResult::Forward;
                        }
                        // Lối thoát khẩn cấp, dùng được kể cả khi phím chính bị cấu hình sai.
                        if mods.ctrl && mods.alt && sym == keysyms::KEY_BackSpace {
                            return FilterResult::Intercept(Action::Quit);
                        }
                        // Ctrl+Alt+T: mở terminal như Ubuntu, KDE (không cần phím chính).
                        let latin = handle.raw_latin_sym_or_raw_current_sym().map(|s| s.raw());
                        if mods.ctrl && mods.alt && !mods.shift && latin == Some(keysyms::KEY_t) {
                            return FilterResult::Intercept(Action::Terminal);
                        }
                        // Alt+Tab như mọi desktop khác, dù phím chính là Alt hay Super.
                        if (mods.alt || held)
                            && !mods.ctrl
                            && matches!(latin, Some(keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab))
                        {
                            return FilterResult::Intercept(Action::Switch(if mods.shift { -1 } else { 1 }));
                        }
                        // Chụp màn hình bằng Spectacle, phím như KDE: Print mở Spectacle, Shift+Print
                        // chụp cả màn hình, phím chính+Print chụp cửa sổ đang chọn.
                        if latin == Some(keysyms::KEY_Print) || sym == keysyms::KEY_Print {
                            let args: &'static [&'static str] =
                                if held { &["-a"] } else if mods.shift { &["-f"] } else { &[] };
                            return FilterResult::Intercept(Action::Screenshot(args));
                        }
                        if !held {
                            return FilterResult::Forward;
                        }
                        match binding(handle.raw_latin_sym_or_raw_current_sym(), mods.shift, mods.ctrl) {
                            Some(a) => FilterResult::Intercept(a),
                            None => FilterResult::Forward,
                        }
                    },
                );
                if std::mem::take(&mut self.launcher_request) {
                    self.send_toggle(ipc::BarSurface::Launcher);
                }
                if let Some(Action::Media(press)) = action {
                    self.media_key_pressed(press);
                } else if let Some(a) = action {
                    self.run_action(a);
                } else if locked && pressed && !self.lock.owner_alive() {
                    // Chương trình khoá đã chết, màn hình vẫn che: bấm phím bất kỳ để mở lại nó.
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
