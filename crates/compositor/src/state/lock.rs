#![cfg(target_os = "linux")]
//! Khoá màn hình (giao thức ext-session-lock) và tự khoá khi không dùng máy.
//!
//! - Chương trình khoá (`tre-lock`, hoặc swaylock…) xin khoá. Compositor thôi vẽ cửa sổ
//!   và thanh bar, chỉ vẽ bề mặt của chương trình khoá, chỉ gửi phím/chuột cho nó, và chỉ báo
//!   "đã khoá" sau khi mọi màn hình đã thật sự hiện một khung hình che kín.
//! - Chương trình khoá tự kiểm tra mật khẩu rồi xin mở khoá. Chỉ đúng chương trình đang giữ khoá
//!   mới mở được; chương trình khác xin hộ thì bị ngắt kết nối.
//! - Chương trình khoá chết giữa chừng thì màn hình vẫn bị che; bấm một phím bất kỳ để mở lại nó.
//! - Không đụng chuột/bàn phím trong `lock-after` phút (cấu hình) thì tự khoá, trừ khi một cửa sổ
//!   đang hiện xin giữ màn hình (idle-inhibit, ví dụ trình phát video đang chạy).

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use smithay::input::pointer::CursorImageStatus;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{IsAlive, Logical, Point, SERIAL_COUNTER};
use smithay::wayland::session_lock::{LockSurface, SessionLocker};

use crate::state::Comp;
use crate::state::surface::root_surface;

/// Chương trình khoá màn hình.
pub enum LockCommand {
    /// Lệnh trong cấu hình (`lock-command`), chạy qua `sh -c`.
    Shell(String),
    /// tre-lock của distro.
    Program(PathBuf),
}

#[derive(Default)]
enum Phase {
    #[default]
    Unlocked,
    /// Đã nhận yêu cầu khoá, đang chờ mọi màn hình hiện một khung hình che kín.
    Locking(SessionLocker),
    Locked,
}

/// Kết quả một lần xin khoá.
pub enum LockRequest {
    /// Đã có chương trình khoá khác còn sống đang giữ khoá.
    Refused,
    /// Chương trình khoá cũ đã chết: chương trình mới tiếp quản màn khoá đang có.
    TakenOver,
    /// Bắt đầu khoá: chờ mọi màn hình hiện xong một khung che kín.
    Started,
}

pub struct Lock {
    phase: Phase,
    /// Đối tượng khoá của chương trình đang giữ khoá, để biết nó còn sống không.
    owner: Option<ExtSessionLockV1>,
    /// Bề mặt của chương trình khoá trên từng màn hình.
    surfaces: Vec<(Output, LockSurface)>,
    /// Màn hình chưa hiện xong khung hình che kín (lúc đang khoá).
    unconfirmed: Vec<Output>,
    last_spawn: Option<Instant>,
    /// Lần cuối có phím bấm hay chuột di chuyển.
    last_activity: Instant,
    /// Bề mặt đang xin giữ màn hình (idle-inhibit).
    inhibitors: Vec<WlSurface>,
    command: Option<LockCommand>,
}

impl Lock {
    pub fn new(command: Option<LockCommand>) -> Self {
        Self {
            phase: Phase::Unlocked,
            owner: None,
            surfaces: Vec::new(),
            unconfirmed: Vec::new(),
            last_spawn: None,
            last_activity: Instant::now(),
            inhibitors: Vec::new(),
            command,
        }
    }

    /// Đang khoá hoặc đang chờ khoá: không được hiện gì của app, không gửi phím chuột cho app.
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Unlocked)
    }

    /// Đã khoá xong: mọi màn hình đã hiện màn khoá, chương trình khoá đã được báo.
    pub fn locked(&self) -> bool {
        matches!(self.phase, Phase::Locked)
    }

    /// Chương trình giữ khoá còn chạy.
    pub fn owner_alive(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| o.is_alive())
    }

    pub fn surface_on(&self, output: &Output) -> Option<&LockSurface> {
        self.surfaces.iter().find(|(o, s)| o == output && s.alive()).map(|(_, s)| s)
    }

    pub fn surfaces(&self) -> impl Iterator<Item = &(Output, LockSurface)> {
        self.surfaces.iter().filter(|(_, s)| s.alive())
    }

    /// Chương trình khoá xin khoá (`confirmation`); `outputs`: các màn hình phải che kín trước khi báo
    /// "đã khoá".
    pub fn request(&mut self, confirmation: SessionLocker, outputs: impl Iterator<Item = Output>) -> LockRequest {
        if self.active() {
            if self.owner_alive() {
                return LockRequest::Refused; // bỏ `confirmation` = báo "finished" cho chương trình vừa xin
            }
            // Chương trình khoá cũ đã chết, màn hình vẫn đang che: chương trình mới tiếp quản.
            self.owner = Some(confirmation.ext_session_lock().clone());
            self.surfaces.retain(|(_, s)| s.alive());
            if matches!(self.phase, Phase::Locked) {
                confirmation.lock();
            } else {
                self.phase = Phase::Locking(confirmation);
            }
            return LockRequest::TakenOver;
        }
        self.owner = Some(confirmation.ext_session_lock().clone());
        self.phase = Phase::Locking(confirmation);
        self.unconfirmed = outputs.collect();
        LockRequest::Started
    }

    /// Chương trình giữ khoá đã mở khoá.
    pub fn unlocked(&mut self) {
        self.phase = Phase::Unlocked;
        self.owner = None;
        self.surfaces.clear();
        self.unconfirmed.clear();
        self.last_activity = Instant::now();
    }

    /// Bề mặt khoá mới cho màn hình `output` (thay bề mặt cũ của màn hình đó).
    pub fn add_surface(&mut self, output: Output, surface: LockSurface) {
        self.surfaces.retain(|(o, s)| s.alive() && *o != output);
        self.surfaces.push((output, surface));
    }

    /// `lock` là đối tượng khoá của chương trình đang giữ khoá.
    pub fn is_owner(&self, lock: &ExtSessionLockV1) -> bool {
        self.owner.as_ref() == Some(lock)
    }

    /// Bề mặt `surface` xin giữ màn hình (idle-inhibit): không tự khoá khi nó đang hiện.
    pub fn inhibit(&mut self, surface: WlSurface) {
        self.inhibitors.push(surface);
    }

    pub fn uninhibit(&mut self, surface: &WlSurface) {
        self.inhibitors.retain(|s| s != surface);
    }

    /// Lệnh mở chương trình khoá lúc `now`. `None` nếu vừa mở trong 2 giây qua (bấm phím khoá liên
    /// tục), hoặc không có chương trình khoá nào.
    pub fn locker_command(&mut self, now: Instant) -> Option<Command> {
        if self.last_spawn.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2)) {
            return None;
        }
        self.last_spawn = Some(now);
        match &self.command {
            Some(LockCommand::Shell(cmd)) => Some(crate::ports::shell(cmd)),
            Some(LockCommand::Program(path)) => Some(Command::new(path)),
            None => {
                eprintln!("Không tìm thấy tre-lock (hoặc lock-command trong cấu hình): không khoá được.");
                None
            }
        }
    }

    /// Màn hình `output` cần hiện một khung hình che kín trước khi báo "đã khoá".
    pub fn awaiting(&self, output: &Output) -> bool {
        matches!(self.phase, Phase::Locking(_)) && self.unconfirmed.contains(output)
    }
}

impl Comp {
    /// Mở chương trình khoá màn hình (phím tắt, nút trên thanh bar, hết thời gian chờ).
    pub fn spawn_locker(&mut self) {
        if self.lock.active() && self.lock.owner_alive() {
            return;
        }
        let Some(mut cmd) = self.lock.locker_command(Instant::now()) else { return };
        if let Err(e) = self.launcher.spawn(&mut cmd) {
            eprintln!("Không mở được chương trình khoá màn hình: {e}");
        }
    }

    /// Bề mặt khoá của màn hình chứa điểm `pos`, kèm vị trí của nó.
    pub fn lock_surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self
            .space
            .outputs()
            .find(|o| self.space.output_geometry(o).is_some_and(|g| g.to_f64().contains(pos)))?;
        let loc = self.space.output_geometry(output)?.loc;
        let surface = self.lock.surface_on(output)?;
        Some((surface.wl_surface().clone(), loc.to_f64()))
    }

    /// Bề mặt khoá nhận bàn phím: trên màn hình có con trỏ, không có thì màn hình bất kỳ.
    pub fn lock_focus(&self) -> Option<WlSurface> {
        let pos = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        self.lock_surface_under(pos)
            .map(|(s, _)| s)
            .or_else(|| self.lock.surfaces().next().map(|(_, s)| s.wl_surface().clone()))
    }

    /// Màn hình `output` vừa hiện một khung hình đã che kín.
    pub fn lock_frame_shown(&mut self, output: &Output) {
        self.lock.unconfirmed.retain(|o| o != output);
        self.check_lock_confirmed();
    }

    /// Mọi màn hình (còn cắm) đã che kín thì báo "đã khoá" cho chương trình khoá.
    pub fn check_lock_confirmed(&mut self) {
        if !matches!(self.lock.phase, Phase::Locking(_)) {
            return;
        }
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        self.lock.unconfirmed.retain(|o| outputs.contains(o));
        if self.lock.unconfirmed.is_empty()
            && let Phase::Locking(locker) = std::mem::replace(&mut self.lock.phase, Phase::Locked)
        {
            locker.lock();
            eprintln!("Đã khoá màn hình.");
            self.screen_off_after_lock();
        }
    }

    /// Màn hình đổi cỡ hoặc đổi tỉ lệ: báo cỡ mới cho các bề mặt khoá.
    pub fn resize_lock_surfaces(&self) {
        for (output, surface) in self.lock.surfaces() {
            if let Some(geo) = self.space.output_geometry(output) {
                surface.with_pending_state(|s| s.size = Some((geo.size.w as u32, geo.size.h as u32).into()));
                surface.send_configure();
            }
        }
    }

    pub fn note_activity(&mut self) {
        self.lock.last_activity = Instant::now();
    }

    /// Gọi định kỳ: không dùng máy đủ lâu thì khoá.
    pub fn idle_tick(&mut self) {
        let after = self.config.lock_after_secs;
        if after == 0 || self.lock.active() {
            return;
        }
        if self.idle_inhibited() {
            self.lock.last_activity = Instant::now();
            return;
        }
        if self.lock.last_activity.elapsed() >= Duration::from_secs(after) {
            self.lock.last_activity = Instant::now();
            eprintln!("Không dùng máy {} phút: khoá màn hình.", after / 60);
            self.spawn_locker();
        }
    }

    /// Có cửa sổ đang hiện xin giữ màn hình (ví dụ đang xem video).
    fn idle_inhibited(&mut self) -> bool {
        self.lock.inhibitors.retain(|s| s.alive());
        self.lock.inhibitors.iter().any(|s| {
            let root = root_surface(s);
            self.desks
                .id_of(&root)
                .and_then(|id| self.desks.window(id))
                .is_some_and(|w| self.space.elements().any(|e| e == w))
        })
    }

    /// Bắt đầu khoá: bỏ mọi thao tác dở (menu đang mở, đang kéo khe), lấy bàn phím chuột khỏi app.
    pub(crate) fn enter_lock(&mut self) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = self.start_time.elapsed().as_millis() as u32;
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, serial, time);
        }
        self.drag = None;
        self.hover_divider = None;
        self.swallow_release = false;
        self.update_cursor();
        self.cursor_status = CursorImageStatus::default_named();
        self.arrange();
        self.refresh_pointer_focus();
        self.queue_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fake::Spawned;

    #[test]
    fn locker_is_not_started_twice_in_a_row() {
        let mut lock = Lock::new(Some(LockCommand::Program("/usr/bin/tre-lock".into())));
        let t0 = Instant::now();
        let cmd = lock.locker_command(t0).expect("lần đầu mở");
        assert_eq!(Spawned::of(&cmd).program, "/usr/bin/tre-lock");
        assert!(lock.locker_command(t0 + Duration::from_millis(500)).is_none(), "bấm lại ngay: bỏ qua");
        assert!(lock.locker_command(t0 + Duration::from_secs(3)).is_some(), "sau 2 giây thì mở lại được");
        let mut shell = Lock::new(Some(LockCommand::Shell("swaylock -f".into())));
        assert_eq!(Spawned::of(&shell.locker_command(t0).unwrap()).args, ["-c", "swaylock -f"]);
        assert!(Lock::new(None).locker_command(t0).is_none());
    }
}
