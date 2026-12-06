#![cfg(target_os = "linux")]
//! Làm việc của phím tắt (`keys::Action`): đổi desktop, chuyển cửa sổ, mở terminal, chụp màn hình…

use layout::Policy;

use crate::input::keys::Action;
use crate::ports::ProcessLauncher;
use crate::state::Comp;
use crate::state::desks::{Desk, float_area};

/// Mở Spectacle (trình chụp màn hình của KDE) với tham số `args` (`-r` vùng, `-f` cả màn hình,
/// `-a` cửa sổ đang chọn). Spectacle chụp qua dịch vụ D-Bus của compositor (`services::screenshot`).
fn spawn_spectacle(launcher: &mut dyn ProcessLauncher, args: &[&str]) {
    if !platform::path::program_exists("spectacle") {
        eprintln!("Chưa cài spectacle (trình chụp màn hình của KDE): sudo pacman -S spectacle");
        return;
    }
    if let Err(e) = launcher.spawn(std::process::Command::new("spectacle").args(args)) {
        eprintln!("Không mở được spectacle: {e}");
    }
}

/// Mở terminal: `terminal =` trong cấu hình (`configured`), biến `TERMINAL`, terminal mặc định của
/// KDE, rồi tre-term, konsole, ghostty, foot… (xem `domain::apps`). Lệnh có thể kèm tham số.
pub fn spawn_terminal(launcher: &mut dyn ProcessLauncher, configured: Option<&str>) {
    spawn_terminal_with(launcher, configured, &[]);
}

/// Mở terminal (như `spawn_terminal`) với thêm tham số `extra`, ví dụ `-e sh -c lệnh` để chạy một
/// app dòng lệnh. Trả về `false` nếu không mở được terminal nào.
pub fn spawn_terminal_with(launcher: &mut dyn ProcessLauncher, configured: Option<&str>, extra: &[&str]) -> bool {
    let kde = platform::xdg::kdeglobals()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| crate::domain::apps::kde_terminal(&t));
    let env = std::env::var("TERMINAL").ok();
    let candidates = crate::domain::apps::terminal_candidates(configured, env.as_deref(), kde.as_deref());
    if spawn_first_terminal(launcher, &candidates, extra, platform::path::program_exists) {
        return true;
    }
    eprintln!("Không mở được terminal nào. Đặt `terminal = …` trong cấu hình hoặc cài tre-term/konsole.");
    false
}

/// Mở terminal đầu tiên trong `candidates` có trên máy (`exists`) và mở được.
fn spawn_first_terminal(launcher: &mut dyn ProcessLauncher, candidates: &[String], extra: &[&str], exists: impl Fn(&str) -> bool) -> bool {
    for cand in candidates {
        let Some((prog, args)) = crate::domain::apps::terminal_command(cand) else { continue };
        if !exists(&prog) {
            continue;
        }
        if launcher.spawn(std::process::Command::new(&prog).args(&args).args(extra)).is_ok() {
            return true;
        }
    }
    false
}

impl Comp {
    pub fn run_action(&mut self, action: Action) {
        let out = self.usable_rect();
        match action {
            Action::Desk(d) => self.desks.desk = d,
            Action::Terminal => spawn_terminal(&mut *self.launcher, self.config.terminal.as_deref()),
            Action::Screenshot(args) => spawn_spectacle(&mut *self.launcher, args),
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
            Action::Shove(dir) => {
                if let Some(id) = self.desks.focused().filter(|&id| self.desks.is_floating(id)) {
                    if let Some(f) = self.desks.float_of_mut(id) {
                        let next = layout::Snap::step(f.snap(id), dir);
                        f.set_snap(id, next, float_area(out));
                    }
                } else if !self.desks.swap_dir(dir, out) {
                    return;
                }
            }
            Action::Resize(dir) => {
                if !self.desks.resize_dir(dir, out) {
                    return;
                }
            }
            Action::Zoom => match self.desks.desk {
                Desk::Two => {
                    let on = self.desks.zoomed().is_none();
                    if !self.desks.set_zoom(on) {
                        return;
                    }
                }
                Desk::Three => {
                    let Some(id) = self.desks.focused().filter(|&id| self.desks.floating.contains(id)) else { return };
                    let on = !self.desks.floating.is_maximized(id);
                    self.desks.floating.set_maximized(id, on, float_area(out));
                }
                Desk::One => return,
            },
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
            Action::ScreenOff => {
                self.screen_off();
                return;
            }
            Action::Wake => {
                self.wake_screens("bấm phím");
                return;
            }
            Action::Scale(step) => {
                self.change_scale(step); // tự xếp lại mọi thứ
                return;
            }
            Action::Quit => self.loop_signal.stop(),
            Action::VtSwitch(vt) => {
                self.backend.change_vt(vt);
                return;
            }
            Action::Media(press) => {
                self.send_key(press);
                return;
            }
            Action::Clipboard => {
                self.send_toggle(ipc::BarSurface::Clipboard);
                return;
            }
        }
        self.arrange();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fake::FakeLauncher;

    #[test]
    fn first_installed_terminal_is_opened() {
        let mut fake = FakeLauncher::default();
        let candidates: Vec<String> = ["kitty", "konsole", "foot"].map(String::from).into();
        let installed = |p: &str| p != "kitty";
        assert!(spawn_first_terminal(&mut fake, &candidates, &["-e", "htop"], installed));
        assert_eq!(fake.spawned.len(), 1);
        assert_eq!(fake.spawned[0].program, "konsole");
        assert_eq!(fake.spawned[0].args, ["--hide-menubar", "--hide-toolbars", "-e", "htop"]);
        // Mở lỗi thì thử terminal sau.
        let mut fake = FakeLauncher::default();
        fake.missing.insert("konsole".into());
        assert!(spawn_first_terminal(&mut fake, &candidates, &[], installed));
        assert_eq!(fake.spawned[0].program, "foot");
        assert!(!spawn_first_terminal(&mut FakeLauncher::default(), &candidates, &[], |_| false));
    }
}
