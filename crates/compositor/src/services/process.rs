//! Chương trình con của compositor.
//!
//! - Thanh bar: sập (hay bị tắt) thì mở lại ngay. Nếu nó cứ sập ngay sau khi mở (cài hỏng, thiếu
//!   thư viện…) thì chờ lâu dần, 1, 2, 4… tối đa 30 giây, để không quay vòng tốn máy.
//! - Màn hình đăng nhập (`tre --greeter`): chương trình đăng nhập thoát thì compositor thoát theo.
//! - Mọi chương trình khác mở từ compositor (terminal, màn khoá, autostart, xwayland-satellite…):
//!   thoát thì được dọn, không nằm lại thành tiến trình "zombie" tới hết phiên.
//!
//! Một đồng hồ mỗi giây gọi `Bar::tick` và `Children::reap`; không dùng tín hiệu SIGCHLD, vì đổi
//! cách xử lý tín hiệu thì app con thừa hưởng theo.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use crate::ports::ProcessLauncher;

/// Chương trình con chạy ở mức ưu tiên CPU thường (nice 0), không thừa kế mức của compositor:
/// compositor được ananicy-cpp đặt nice -12 (packaging/ananicy-tre.rules), app mở từ nó
/// không nên giành CPU như vậy; còn nếu compositor bị nice 16 (thừa kế từ màn hình đăng nhập) thì
/// app cũng không nên chậm theo (hạ nice cần quyền nên khi đó lệnh này không làm gì).
fn normal_priority(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // An toàn: setpriority là lời gọi hệ thống, dùng được giữa fork và exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 0);
            Ok(())
        })
    }
}

/// Các chương trình con đang chạy (trừ thanh bar), chờ dọn khi thoát.
#[derive(Default)]
pub struct Children {
    list: Vec<Child>,
}

impl ProcessLauncher for Children {
    fn spawn(&mut self, cmd: &mut Command) -> std::io::Result<u32> {
        let child = normal_priority(cmd).spawn()?;
        let pid = child.id();
        self.list.push(child);
        Ok(pid)
    }

    fn has_exited(&mut self, pid: u32) -> bool {
        self.list.iter_mut().find(|c| c.id() == pid).is_none_or(|c| !matches!(c.try_wait(), Ok(None)))
    }

    fn reap(&mut self) {
        self.list.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
    }
}

/// Thanh bar chạy được chừng này thì coi là ổn: lần sập sau mở lại ngay.
const STABLE: Duration = Duration::from_secs(30);
const MIN_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(30);

/// Chờ bao lâu rồi mở lại thanh bar vừa thoát, biết nó đã chạy được bao lâu và lần chờ trước.
fn restart_delay(ran_for: Duration, prev: Duration) -> Duration {
    if ran_for >= STABLE {
        Duration::ZERO
    } else {
        (prev * 2).clamp(MIN_DELAY, MAX_DELAY)
    }
}

/// Thanh bar, được giữ cho luôn chạy.
pub struct Bar {
    path: PathBuf,
    child: Option<Child>,
    started: Instant,
    delay: Duration,
    next_start: Option<Instant>,
}

impl Bar {
    /// Mở thanh bar ở `path`.
    pub fn start(path: PathBuf) -> Self {
        let now = Instant::now();
        let mut bar = Self { path, child: None, started: now, delay: Duration::ZERO, next_start: None };
        bar.launch(now);
        bar
    }

    fn launch(&mut self, now: Instant) {
        self.started = now;
        self.next_start = None;
        match normal_priority(&mut Command::new(&self.path)).spawn() {
            Ok(child) => self.child = Some(child),
            Err(e) => {
                eprintln!("Không mở được thanh bar {}: {e}", self.path.display());
                self.schedule(now);
            }
        }
    }

    fn schedule(&mut self, now: Instant) {
        self.delay = restart_delay(now.duration_since(self.started), self.delay);
        self.next_start = Some(now + self.delay);
        eprintln!("Mở lại thanh bar sau {} giây.", self.delay.as_secs());
    }

    /// Thanh bar đã thoát thì hẹn giờ mở lại; tới giờ thì mở.
    pub fn tick(&mut self, now: Instant) {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => return,
                Ok(Some(status)) => eprintln!("Thanh bar đã thoát ({status})."),
                Err(e) => eprintln!("Không theo dõi được thanh bar: {e}"),
            }
            self.child = None;
            self.schedule(now);
        }
        if self.next_start.is_some_and(|t| now >= t) {
            self.launch(now);
        }
    }
}

/// Chương trình đăng nhập của `tre --greeter` (greetd mở compositor, compositor mở chương trình này).
pub struct Greeter {
    child: Child,
}

impl Greeter {
    pub fn start(path: &std::path::Path) -> std::io::Result<Self> {
        let child = normal_priority(&mut Command::new(path)).spawn().map_err(|e| {
            std::io::Error::new(e.kind(), format!("không mở được màn hình đăng nhập {}: {e}", path.display()))
        })?;
        Ok(Self { child })
    }

    /// Mã thoát nếu chương trình đã thoát (bị giết bằng tín hiệu, hay không theo dõi được: 1).
    pub fn exited(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(status.code().unwrap_or(1)),
            Err(e) => {
                eprintln!("Không theo dõi được màn hình đăng nhập: {e}");
                Some(1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn restarts_at_once_after_a_long_run_and_backs_off_on_quick_crashes() {
        // Chạy lâu rồi mới sập: mở lại ngay.
        assert_eq!(restart_delay(S(600), S(8)), Duration::ZERO);
        // Sập ngay sau khi mở: 1, 2, 4… giây, không quá 30.
        let mut d = Duration::ZERO;
        let mut seen = Vec::new();
        for _ in 0..7 {
            d = restart_delay(Duration::from_millis(200), d);
            seen.push(d.as_secs());
        }
        assert_eq!(seen, [1, 2, 4, 8, 16, 30, 30]);
        // Chạy ổn một lúc thì lần sau lại mở ngay, rồi sập nhanh thì bắt đầu lại từ 1 giây.
        assert_eq!(restart_delay(S(45), d), Duration::ZERO);
        assert_eq!(restart_delay(S(1), Duration::ZERO), S(1));
    }

    #[cfg(unix)]
    #[test]
    fn bar_is_started_again_after_it_exits() {
        // "Thanh bar" giả: chạy rồi thoát ngay.
        let mut bar = Bar::start(PathBuf::from("/usr/bin/true"));
        let first = bar.child.as_ref().map(Child::id);
        assert!(first.is_some());
        let t0 = Instant::now();
        // Chờ nó thoát thật rồi mới tick.
        while bar.child.as_mut().unwrap().try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        // try_wait đã lấy trạng thái thoát; tick sau đó vẫn phải thấy nó đã thoát.
        bar.tick(t0);
        assert!(bar.child.is_none(), "đã thoát thì thôi giữ");
        assert_eq!(bar.next_start, Some(t0 + S(1)), "sập ngay sau khi mở: chờ 1 giây");
        bar.tick(t0 + Duration::from_millis(500));
        assert!(bar.child.is_none(), "chưa tới giờ");
        bar.tick(t0 + S(1));
        let second = bar.child.as_ref().map(Child::id);
        assert!(second.is_some() && second != first, "đã mở lại");
    }

    #[cfg(unix)]
    #[test]
    fn greeter_exit_code_is_reported() {
        let wait = |path: &str| {
            let mut g = Greeter::start(std::path::Path::new(path)).unwrap();
            let deadline = Instant::now() + S(5);
            loop {
                if let Some(code) = g.exited() {
                    return code;
                }
                assert!(Instant::now() < deadline, "{path} chưa thoát");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(wait("/usr/bin/true"), 0);
        assert_eq!(wait("/usr/bin/false"), 1);
        assert!(Greeter::start(std::path::Path::new("/khong/co/chuong-trinh")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn exited_children_are_reaped() {
        let mut children = Children::default();
        let pid = children.spawn(&mut Command::new("/usr/bin/true")).unwrap();
        let deadline = Instant::now() + S(5);
        loop {
            children.reap();
            if children.list.is_empty() || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(children.list.is_empty());
        assert!(children.has_exited(pid), "không còn theo dõi thì coi như đã thoát");
    }
}
