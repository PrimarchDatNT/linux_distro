#![cfg(target_os = "linux")]
//! Khoá màn hình (giao thức ext-session-lock) và tự khoá khi không dùng máy.
//!
//! - Chương trình khoá (`linux-distro-lock`, hoặc swaylock…) xin khoá. Compositor thôi vẽ cửa sổ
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

use smithay::delegate_idle_inhibit;
use smithay::input::pointer::CursorImageStatus;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource};
use smithay::utils::{IsAlive, Logical, Point, SERIAL_COUNTER};
use smithay::wayland::compositor::get_parent;
use smithay::wayland::idle_inhibit::IdleInhibitHandler;
use smithay::wayland::session_lock::{
    ExtLockSurfaceUserData, LockSurface, SessionLockHandler, SessionLockManagerGlobalData, SessionLockManagerState,
    SessionLockState, SessionLocker,
};

use crate::state::Comp;

/// Chương trình khoá màn hình.
pub enum LockCommand {
    /// Lệnh trong cấu hình (`lock-command`), chạy qua `sh -c`.
    Shell(String),
    /// linux-distro-lock của distro.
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
        let now = Instant::now();
        if self.lock.last_spawn.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2)) {
            return;
        }
        self.lock.last_spawn = Some(now);
        let result = match &self.lock.command {
            Some(LockCommand::Shell(cmd)) => crate::children::spawn(Command::new("sh").args(["-c", cmd])),
            Some(LockCommand::Program(path)) => crate::children::spawn(&mut Command::new(path)),
            None => {
                eprintln!("Không tìm thấy linux-distro-lock (hoặc lock-command trong cấu hình): không khoá được.");
                return;
            }
        };
        if let Err(e) = result {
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
        if self.lock.unconfirmed.is_empty() {
            if let Phase::Locking(locker) = std::mem::replace(&mut self.lock.phase, Phase::Locked) {
                locker.lock();
                eprintln!("Đã khoá màn hình.");
            }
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
            let mut root = s.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            self.desks
                .id_of(&root)
                .and_then(|id| self.desks.window(id))
                .is_some_and(|w| self.space.elements().any(|e| e == w))
        })
    }

    /// Bắt đầu khoá: bỏ mọi thao tác dở (menu đang mở, đang kéo khe), lấy bàn phím chuột khỏi app.
    fn enter_lock(&mut self) {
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

impl SessionLockHandler for Comp {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        if self.lock.active() {
            if self.lock.owner_alive() {
                eprintln!("Đã có chương trình khoá khác đang giữ khoá: từ chối yêu cầu mới.");
                return; // bỏ `confirmation` = báo "finished" cho chương trình vừa xin
            }
            // Chương trình khoá cũ đã chết, màn hình vẫn đang che: chương trình mới tiếp quản.
            self.lock.owner = Some(confirmation.ext_session_lock().clone());
            self.lock.surfaces.retain(|(_, s)| s.alive());
            if matches!(self.lock.phase, Phase::Locked) {
                confirmation.lock();
            } else {
                self.lock.phase = Phase::Locking(confirmation);
            }
            return;
        }
        eprintln!("Khoá màn hình…");
        self.lock.owner = Some(confirmation.ext_session_lock().clone());
        self.lock.phase = Phase::Locking(confirmation);
        self.lock.unconfirmed = self.space.outputs().cloned().collect();
        self.enter_lock();
        self.check_lock_confirmed();
    }

    fn unlock(&mut self) {
        eprintln!("Mở khoá màn hình.");
        self.lock.phase = Phase::Unlocked;
        self.lock.owner = None;
        self.lock.surfaces.clear();
        self.lock.unconfirmed.clear();
        self.lock.last_activity = Instant::now();
        self.arrange();
        self.refresh_pointer_focus();
        self.queue_redraw();
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        let Some(output) = Output::from_resource(&wl_output) else { return };
        if let Some(geo) = self.space.output_geometry(&output) {
            surface.with_pending_state(|s| s.size = Some((geo.size.w as u32, geo.size.h as u32).into()));
        }
        crate::output::send_scale(surface.wl_surface(), &output);
        self.lock.surfaces.retain(|(o, s)| s.alive() && *o != output);
        self.lock.surfaces.push((output, surface));
        // Bàn phím và chuột chuyển sang bề mặt khoá vừa có.
        self.arrange();
        self.refresh_pointer_focus();
    }
}

// Như `delegate_session_lock!` của Smithay, nhưng tự xử lý ext_session_lock_v1 để chặn chương
// trình không giữ khoá: Smithay 0.7 vẫn gọi `unlock()` cả khi yêu cầu mở khoá đến từ một đối
// tượng khoá đã bị từ chối, và vẫn nhận bề mặt khoá từ nó (có thể dựng màn khoá giả để lừa mật khẩu).
smithay::reexports::wayland_server::delegate_global_dispatch!(Comp: [
    ExtSessionLockManagerV1: SessionLockManagerGlobalData
] => SessionLockManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(Comp: [
    ExtSessionLockManagerV1: ()
] => SessionLockManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(Comp: [
    ExtSessionLockSurfaceV1: ExtLockSurfaceUserData
] => SessionLockManagerState);

impl Dispatch<ExtSessionLockV1, SessionLockState> for Comp {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ExtSessionLockV1,
        request: ext_session_lock_v1::Request,
        data: &SessionLockState,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let is_owner = state.lock.owner.as_ref() == Some(resource);
        match request {
            ext_session_lock_v1::Request::UnlockAndDestroy if !is_owner => {
                eprintln!("Một chương trình không giữ khoá xin mở khoá màn hình: ngắt kết nối nó.");
                resource.post_error(ext_session_lock_v1::Error::InvalidUnlock, "this lock does not hold the session lock");
            }
            ext_session_lock_v1::Request::GetLockSurface { id, .. } if !is_owner => {
                eprintln!("Một chương trình không giữ khoá xin hiện bề mặt khoá: ngắt kết nối nó.");
                data_init.post_error(id, ext_session_lock_v1::Error::InvalidUnlock, "this lock does not hold the session lock");
            }
            request => {
                <SessionLockManagerState as Dispatch<ExtSessionLockV1, SessionLockState, Self>>::request(
                    state, client, resource, request, data, dh, data_init,
                );
            }
        }
    }
}

impl IdleInhibitHandler for Comp {
    fn inhibit(&mut self, surface: WlSurface) {
        self.lock.inhibitors.push(surface);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.lock.inhibitors.retain(|s| *s != surface);
    }
}

delegate_idle_inhibit!(Comp);
