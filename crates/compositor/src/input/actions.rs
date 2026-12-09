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
///
/// Báo tre-prefetch như app mở từ menu (`services::prefetch`), tên gói là tên chương trình
/// (`tre-term`, cùng tên file .desktop của nó): gói gồm cả shell và những gì shell nạp lúc mở (tiến
/// trình con của terminal), lần sau đọc trước, và lúc khởi động đọc sẵn nếu hay mở. Trên lapHP zsh
/// (manjaro-zsh-config, zoxide, fzf) mất 0,7–1,0 giây khi file còn nguội, 0,1 giây khi đã trong RAM;
/// trước 0.44.0 terminal mở bằng phím tắt không bao giờ có gói.
pub fn spawn_terminal(launcher: &mut dyn ProcessLauncher, configured: Option<&str>) {
    let Some((_pid, _program)) = open_terminal(launcher, configured, &[]) else { return };
    #[cfg(target_os = "linux")]
    crate::services::prefetch::notify(_pid, terminal_app_id(&_program));
}

/// Mở terminal (như `spawn_terminal`) với thêm tham số `extra`, ví dụ `-e sh -c lệnh` để chạy một
/// app dòng lệnh. Trả về `false` nếu không mở được terminal nào.
pub fn spawn_terminal_with(launcher: &mut dyn ProcessLauncher, configured: Option<&str>, extra: &[&str]) -> bool {
    open_terminal(launcher, configured, extra).is_some()
}

/// Mở terminal; trả về mã tiến trình và chương trình đã mở.
fn open_terminal(launcher: &mut dyn ProcessLauncher, configured: Option<&str>, extra: &[&str]) -> Option<(u32, String)> {
    let kde = platform::xdg::kdeglobals()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| crate::domain::apps::kde_terminal(&t));
    let env = std::env::var("TERMINAL").ok();
    let candidates = crate::domain::apps::terminal_candidates(configured, env.as_deref(), kde.as_deref());
    let opened = spawn_first_terminal(launcher, &candidates, extra, platform::path::program_exists);
    if opened.is_none() {
        eprintln!("Không mở được terminal nào. Đặt `terminal = …` trong cấu hình hoặc cài tre-term/konsole.");
    }
    opened
}

/// Mở terminal đầu tiên trong `candidates` có trên máy (`exists`) và mở được: mã tiến trình và
/// chương trình.
fn spawn_first_terminal(
    launcher: &mut dyn ProcessLauncher,
    candidates: &[String],
    extra: &[&str],
    exists: impl Fn(&str) -> bool,
) -> Option<(u32, String)> {
    for cand in candidates {
        let Some((prog, args)) = crate::domain::apps::terminal_command(cand) else { continue };
        if !exists(&prog) {
            continue;
        }
        if let Ok(pid) = launcher.spawn(std::process::Command::new(&prog).args(&args).args(extra)) {
            return Some((pid, prog));
        }
    }
    None
}

/// Tên gói đọc trước của terminal: tên chương trình, bỏ đường dẫn.
fn terminal_app_id(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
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
        let (_, program) = spawn_first_terminal(&mut fake, &candidates, &["-e", "htop"], installed).unwrap();
        assert_eq!(program, "konsole");
        assert_eq!(fake.spawned.len(), 1);
        assert_eq!(fake.spawned[0].program, "konsole");
        assert_eq!(fake.spawned[0].args, ["--hide-menubar", "--hide-toolbars", "-e", "htop"]);
        // Mở lỗi thì thử terminal sau.
        let mut fake = FakeLauncher::default();
        fake.missing.insert("konsole".into());
        assert!(spawn_first_terminal(&mut fake, &candidates, &[], installed).is_some());
        assert_eq!(fake.spawned[0].program, "foot");
        assert!(spawn_first_terminal(&mut FakeLauncher::default(), &candidates, &[], |_| false).is_none());
    }

    #[test]
    fn terminal_prefetch_pack_is_named_after_the_program() {
        assert_eq!(terminal_app_id("tre-term"), "tre-term");
        assert_eq!(terminal_app_id("/usr/bin/foot"), "foot");
    }
}
