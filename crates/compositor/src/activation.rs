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
use smithay::delegate_xdg_activation;
use smithay::input::Seat;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};

use crate::state::Comp;

/// Bấm vào thanh bar (biểu tượng ở khay…) rồi trong chừng này app được đưa cửa sổ ra trước.
const BAR_CLICK_GRACE: Duration = Duration::from_secs(3);
/// Mã kích hoạt dùng được trong chừng này kể từ lúc cấp.
const TOKEN_TTL: Duration = Duration::from_secs(10);
/// Sau khi mở app từ menu: cứ chừng này xem app đã mở cửa sổ mới hay đã giao việc cho bản đang
/// chạy, tối đa `LAUNCH_WAIT`.
const LAUNCH_CHECK_EVERY: Duration = Duration::from_millis(400);
const LAUNCH_WAIT: Duration = Duration::from_secs(6);

/// app_id của cửa sổ khớp một trong các tên nhận dạng app: bằng nhau (không phân biệt hoa thường),
/// hoặc app_id kiểu tên miền ngược có đuôi là tên đó (`org.kde.dolphin` với `dolphin`).
pub fn app_matches(app_id: &str, ids: &[String]) -> bool {
    let app_id = app_id.to_ascii_lowercase();
    !app_id.is_empty()
        && ids.iter().map(|id| id.to_ascii_lowercase()).any(|id| !id.is_empty() && (app_id == id || app_id.ends_with(&format!(".{id}"))))
}

impl XdgActivationHandler for Comp {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let allowed = self.activation_allowed(&data);
        self.xdg_activation_state.remove_token(&token);
        if let Some(id) = self.desks.id_of(&surface).filter(|_| allowed) {
            self.activate_window(id);
        }
    }
}

delegate_xdg_activation!(Comp);

impl Comp {
    /// Có cho app đưa cửa sổ ra trước theo mã này không (xem đầu file).
    fn activation_allowed(&self, data: &XdgActivationTokenData) -> bool {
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
        self.desks.window(id).and_then(|w| w.toplevel()).map(crate::handlers::toplevel_app_id).unwrap_or_default()
    }

    /// Mở app từ menu ứng dụng (lệnh chạy qua `sh -c`), kèm mã kích hoạt để app đưa được cửa sổ của
    /// nó ra trước. App đang có cửa sổ thì theo dõi thêm (xem `launch_settled`).
    pub fn launch_app(&mut self, command: &str, app_ids: Vec<String>) {
        let token = self.xdg_activation_state.create_external_token(None).0.as_str().to_string();
        let command = crate::apps::launch_command(command);
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", &command]).env("XDG_ACTIVATION_TOKEN", &token).env("DESKTOP_STARTUP_ID", &token);
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        let pid = match crate::children::spawn_pid(&mut cmd) {
            Ok(pid) => pid,
            Err(e) => {
                eprintln!("Không chạy được {command}: {e}");
                return;
            }
        };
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
        if crate::children::has_exited(pid) {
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
                w.toplevel()
                    .and_then(|t| t.wl_surface().client())
                    .and_then(|c| c.get_credentials(&self.display_handle).ok())
                    .is_some_and(|c| c.pid as u32 == pid)
            })
            .map(|(id, _)| *id)
            .min();
        if let Some(id) = target {
            self.activate_window(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_app_ids() {
        let ids = vec!["slack".to_string(), "Slack".to_string()];
        assert!(app_matches("slack", &ids));
        assert!(app_matches("Slack", &ids));
        assert!(!app_matches("slack-dev", &ids));
        assert!(!app_matches("", &ids));
        assert!(app_matches("org.kde.dolphin", &["dolphin".to_string()]), "app_id kiểu tên miền ngược");
        assert!(!app_matches("org.kde.dolphin", &["phin".to_string()]), "chỉ khớp cả đoạn");
        assert!(app_matches("org.telegram.desktop", &["org.telegram.desktop".to_string()]));
        assert!(!app_matches("konsole", &[String::new()]));
    }
}
