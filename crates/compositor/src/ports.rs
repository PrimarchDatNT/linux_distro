//! Giao diện (port) giữa `Comp` và thế giới bên ngoài mà không gắn với Smithay, để phần dùng nó
//! test được bằng bản giả:
//!
//! - [`ProcessLauncher`]: mở chương trình con (app, terminal, màn khoá, autostart) và theo dõi nó
//!   thoát chưa. Bản thật là `services::process::Children`.
//!
//! Ranh giới còn lại, nơi compositor vẽ ra (phần cứng hay cửa sổ lồng), là trait
//! `render::backend::Backend` (dính kiểu của Smithay nên nằm ở tầng render).

use std::io;
use std::process::Command;

/// Mở chương trình con và theo dõi chúng.
pub trait ProcessLauncher {
    /// Mở chương trình (ưu tiên CPU thường), giữ lại để dọn khi nó thoát; trả về mã tiến trình.
    fn spawn(&mut self, cmd: &mut Command) -> io::Result<u32>;
    /// Chương trình con `pid` đã thoát (hoặc không phải chương trình con đang theo dõi).
    fn has_exited(&mut self, pid: u32) -> bool;
    /// Dọn các chương trình con đã thoát (đồng hồ mỗi giây gọi).
    fn reap(&mut self);
}

/// Lệnh chạy qua `sh -c`.
pub fn shell(command: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", command]);
    cmd
}

/// Bản giả cho test: ghi lại lệnh được mở, không chạy gì.
#[cfg(test)]
pub mod fake {
    use std::collections::HashSet;

    use super::*;

    /// Một lệnh đã "mở".
    #[derive(Clone, Debug, PartialEq)]
    pub struct Spawned {
        pub program: String,
        pub args: Vec<String>,
        pub env: Vec<(String, String)>,
        pub dir: Option<std::path::PathBuf>,
    }

    impl Spawned {
        pub fn of(cmd: &Command) -> Self {
            let s = |o: &std::ffi::OsStr| o.to_string_lossy().into_owned();
            Self {
                program: s(cmd.get_program()),
                args: cmd.get_args().map(s).collect(),
                env: cmd.get_envs().filter_map(|(k, v)| Some((s(k), s(v?)))).collect(),
                dir: cmd.get_current_dir().map(Into::into),
            }
        }
    }

    #[derive(Default)]
    pub struct FakeLauncher {
        pub spawned: Vec<Spawned>,
        /// Mã tiến trình coi như đã thoát.
        pub exited: HashSet<u32>,
        /// Chương trình mở không được (báo lỗi như khi không có file).
        pub missing: HashSet<String>,
        next_pid: u32,
    }

    impl ProcessLauncher for FakeLauncher {
        fn spawn(&mut self, cmd: &mut Command) -> io::Result<u32> {
            let s = Spawned::of(cmd);
            if self.missing.contains(&s.program) {
                return Err(io::ErrorKind::NotFound.into());
            }
            self.spawned.push(s);
            self.next_pid += 1;
            Ok(1000 + self.next_pid)
        }

        fn has_exited(&mut self, pid: u32) -> bool {
            self.exited.contains(&pid)
        }

        fn reap(&mut self) {}
    }
}
