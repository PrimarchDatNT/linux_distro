#![cfg(target_os = "linux")]
//! Đưa cửa sổ của app ra trước khi người dùng muốn, kể cả khi nó ở desktop khác: sang desktop chứa
//! nó, hiện lại nếu đang thu nhỏ, chọn nó.
//!
//! - xdg-activation: app xin đưa cửa sổ của nó ra trước (Slack khi bấm biểu tượng ở khay, bản thứ
//!   hai của app giao việc cho bản đang chạy, app mở link…). Để app không tự giành bàn phím lúc
//!   người dùng đang làm việc khác, chỉ đồng ý khi: mã do compositor cấp lúc mở app từ menu (còn
//!   mới), người dùng vừa bấm vào thanh bar, hoặc app xin trong lúc nó đang giữ bàn phím.
//! - Mở app từ menu ứng dụng: app chỉ chạy một bản (Slack, Telegram, Discord…) đang mở thì bản vừa
//!   mở giao việc cho bản đang chạy rồi thoát, không có cửa sổ mới: compositor đưa cửa sổ đang có ra
//!   trước. App mở được nhiều cửa sổ (konsole, trình duyệt) vẫn mở cửa sổ mới như thường.
//! - Bấm biểu tượng ở khay: thanh bar báo tiến trình sở hữu biểu tượng, compositor đưa cửa sổ của
//!   tiến trình đó ra trước.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use layout::WinId;
use smithay::input::Seat;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::wayland::xdg_activation::XdgActivationTokenData;

use crate::domain::apps::app_matches;
use crate::state::Comp;
use crate::state::surface::{client_pid, toplevel_app_id};

/// Bấm vào thanh bar (biểu tượng ở khay…) rồi trong chừng này app được đưa cửa sổ ra trước.
const BAR_CLICK_GRACE: Duration = Duration::from_secs(3);
/// Mã kích hoạt dùng được trong chừng này kể từ lúc cấp.
const TOKEN_TTL: Duration = Duration::from_secs(10);
/// Sau khi mở app từ menu: cứ chừng này xem app đã mở cửa sổ mới hay đã giao việc cho bản đang
/// chạy, tối đa `LAUNCH_WAIT`.
const LAUNCH_CHECK_EVERY: Duration = Duration::from_millis(400);
const LAUNCH_WAIT: Duration = Duration::from_secs(6);

impl Comp {
    /// Có cho app đưa cửa sổ ra trước theo mã này không (xem đầu file).
    pub(crate) fn activation_allowed(&self, data: &XdgActivationTokenData) -> bool {
        if data.timestamp.elapsed() > TOKEN_TTL {
            return false;
        }
        // Mã compositor cấp khi mở app từ menu ứng dụng.
        if data.client_id.is_none() {
            return true;
        }
        if self.bar_clicked_at.is_some_and(|t| t.elapsed() < BAR_CLICK_GRACE) {
            return true;
        }
        // App xin bằng một lần bấm phím / chuột của chính nó, sau lần bàn phím chuyển sang nó.
        let Some((serial, seat)) = &data.serial else { return false };
        let Some(keyboard) = Seat::<Self>::from_resource(seat).and_then(|s| s.get_keyboard()) else { return false };
        keyboard.last_enter().is_some_and(|last| serial.is_no_older_than(&last))
    }

    /// Đưa cửa sổ ra trước: sang desktop chứa nó, hiện lại nếu đang thu nhỏ, chọn nó. Cửa sổ ở lớp
    /// nổi thì hiện trên mọi desktop, chỉ cần chọn.
    pub fn activate_window(&mut self, id: WinId) {
        if self.lock.active() || self.desks.window(id).is_none() {
            return;
        }
        if let Some(desk) = self.desks.desk_of(id) {
            self.desks.desk = desk;
        }
        self.desks.focus(id);
        self.arrange();
    }

    fn window_app_id(&self, id: WinId) -> String {
        self.desks.window(id).and_then(|w| w.toplevel()).map(toplevel_app_id).unwrap_or_default()
    }

    /// Mở app từ menu ứng dụng (lệnh chạy qua `sh -c`), kèm mã kích hoạt để app đưa được cửa sổ của
    /// nó ra trước. App đang có cửa sổ thì theo dõi thêm (xem `launch_settled`).
    pub fn launch_app(&mut self, command: &str, app_ids: Vec<String>) {
        let token = self.xdg_activation_state.create_external_token(None).0.as_str().to_string();
        let mut cmd = crate::domain::apps::launch_process(command, &token, std::env::var_os("HOME"));
        let pid = match self.launcher.spawn(&mut cmd) {
            Ok(pid) => pid,
            Err(e) => {
                eprintln!("Không chạy được {command}: {e}");
                return;
            }
        };
        // Đọc trước file của app (máy dùng ổ cứng quay): tên file .desktop là tên đầu tiên.
        crate::services::prefetch::notify(pid, app_ids.first().map_or("", String::as_str));
        let before: HashSet<WinId> = self.desks.windows().map(|(id, _)| *id).collect();
        if !before.iter().any(|&id| app_matches(&self.window_app_id(id), &app_ids)) {
            return; // app chưa có cửa sổ nào: cứ để nó mở như thường
        }
        let started = Instant::now();
        let watch = self.loop_handle.insert_source(Timer::from_duration(LAUNCH_CHECK_EVERY), move |_, _, data| {
            if data.state.launch_settled(pid, &app_ids, &before, started) {
                TimeoutAction::Drop
            } else {
                TimeoutAction::ToDuration(LAUNCH_CHECK_EVERY)
            }
        });
        if watch.is_err() {
            eprintln!("Không theo dõi được app vừa mở.");
        }
    }

    /// Xem app vừa mở (tiến trình `pid`) đã mở cửa sổ mới chưa. Chưa mà tiến trình đã thoát (app
    /// chỉ chạy một bản đã giao việc cho bản đang chạy) thì đưa cửa sổ đang có ra trước. Trả về
    /// `true` khi xong việc theo dõi.
    fn launch_settled(&mut self, pid: u32, ids: &[String], before: &HashSet<WinId>, started: Instant) -> bool {
        let opened_new = self.desks.windows().any(|(id, _)| !before.contains(id) && app_matches(&self.window_app_id(*id), ids));
        if opened_new {
            return true;
        }
        if self.launcher.has_exited(pid) {
            // Cửa sổ mở sớm nhất của app (thường là cửa sổ chính).
            let target = before
                .iter()
                .copied()
                .filter(|&id| self.desks.window(id).is_some() && app_matches(&self.window_app_id(id), ids))
                .min();
            if let Some(id) = target {
                self.activate_window(id);
            }
            return true;
        }
        started.elapsed() >= LAUNCH_WAIT
    }

    /// Bấm biểu tượng của app ở khay: đưa cửa sổ của tiến trình `pid` ra trước (cửa sổ mở sớm nhất).
    /// App X11 (chạy qua xwayland-satellite) không khớp được theo tiến trình nên bỏ qua.
    pub fn focus_pid(&mut self, pid: u32) {
        let target = self
            .desks
            .windows()
            .filter(|(_, w)| {
                w.toplevel().and_then(|t| client_pid(t.wl_surface(), &self.display_handle)) == Some(pid)
            })
            .map(|(id, _)| *id)
            .min();
        if let Some(id) = target {
            self.activate_window(id);
        }
    }
}
