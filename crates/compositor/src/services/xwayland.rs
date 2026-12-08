#![cfg(target_os = "linux")]
//! App X11 chạy qua xwayland-satellite (một app Wayland bọc Xwayland), mở khi cần như niri.
//!
//! Lúc vào phiên compositor giữ một số DISPLAY (tệp khoá `/tmp/.X<n>-lock`), mở sẵn socket X11
//! (`/tmp/.X11-unix/X<n>` và bản cùng tên trong không gian tên trừu tượng của Linux) rồi đặt
//! `DISPLAY`, nhưng chưa chạy gì: xwayland-satellite cùng Xwayland tốn khoảng 85 MB RAM (đo trên
//! lapHP) mà phần lớn app giờ chạy thẳng Wayland. App X11 đầu tiên kết nối thì mở xwayland-satellite,
//! đưa nó các socket đã mở (`-listenfd`, có từ bản 0.7), chép tài nguyên Xft vào (`xrdb`) rồi bảo
//! fcitx5 nối vào X (gõ tiếng Việt qua XIM; fcitx5 được mở không kèm `DISPLAY`, xem
//! `app::session::autostart`). Kết nối của app nằm chờ trong hàng đợi của socket nên không mất.
//! xwayland-satellite thoát (sập) thì chờ app X11 kế tiếp.
//!
//! xwayland-satellite cũ không nhận `-listenfd`, hay không mở được socket, thì mở nó ngay lúc vào
//! phiên như trước.
//!
//! Gói TRE kèm một bản xwayland-satellite có vá (`/usr/lib/tre/xwayland-satellite`, xem
//! `packaging/xwayland-satellite/`): bản gốc bỏ qua yêu cầu phóng to (`_NET_WM_STATE_MAXIMIZED_*`)
//! và thu nhỏ (`WM_CHANGE_STATE`) của app X11, nên nút phóng to / thu nhỏ do app tự vẽ (Android
//! Studio, app JetBrains, VLC…) không làm gì. Không có bản đó (chạy bằng cargo) thì dùng bản trong
//! `PATH`.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, Mode as LoopMode, PostAction, RegistrationToken};

use crate::state::Comp;

/// Số DISPLAY được thử, từ :1 (:0 thường là của X server thật).
const DISPLAYS: std::ops::Range<u32> = 1..64;

/// App X11 của phiên: các socket đang chờ và việc theo dõi chúng trong vòng lặp sự kiện.
pub struct Xwayland {
    bin: PathBuf,
    socket: X11Socket,
    /// Theo dõi từng socket (cùng thứ tự với `X11Socket::listeners`); tắt khi xwayland-satellite chạy.
    watches: Vec<RegistrationToken>,
}

/// Chuẩn bị cho app X11 lúc vào phiên (xem đầu module): đặt `DISPLAY`. Gọi khi chương trình còn một
/// luồng. Không có xwayland-satellite thì bỏ `DISPLAY`, để app X11 không lọt sang X server của
/// desktop bên ngoài (khi chạy lồng).
pub fn start(state: &mut Comp) {
    let Some(bin) = satellite_bin() else {
        // An toàn: chương trình vẫn chỉ có một luồng.
        unsafe { std::env::remove_var("DISPLAY") };
        eprintln!("Không có xwayland-satellite: app X11 sẽ không chạy được.");
        return;
    };
    if !supports_listenfd(&bin) {
        eprintln!("xwayland-satellite chưa nhận -listenfd (bản cũ hơn 0.7): mở luôn, không chờ app X11.");
        start_now(state, &bin);
        return;
    }
    let socket = match X11Socket::open(Path::new("/tmp"), true) {
        Ok(socket) => socket,
        Err(e) => {
            eprintln!("Không mở được socket X11 ({e}): mở luôn xwayland-satellite.");
            start_now(state, &bin);
            return;
        }
    };
    let mut watches = Vec::new();
    for (i, listener) in socket.listeners.iter().enumerate() {
        let watched = listener.try_clone().and_then(|fd| {
            let source = Generic::new(fd, Interest::READ, LoopMode::Level);
            state.loop_handle.insert_source(source, move |_, _, data| Ok(data.state.x11_client_waiting(i))).map_err(|e| e.error.into())
        });
        match watched {
            Ok(token) => watches.push(token),
            Err(e) => {
                eprintln!("Không theo dõi được socket X11 ({e}): mở luôn xwayland-satellite.");
                for token in watches {
                    state.loop_handle.remove(token);
                }
                drop(socket);
                start_now(state, &bin);
                return;
            }
        }
    }
    let display = socket.display();
    // An toàn: chương trình vẫn chỉ có một luồng.
    unsafe { std::env::set_var("DISPLAY", &display) };
    eprintln!("App X11: DISPLAY={display}; {} mở khi có app X11 kết nối.", bin.display());
    state.xwayland = Some(Xwayland { bin, socket, watches });
}

/// xwayland-satellite đi kèm gói TRE (`<prefix>/lib/tre/`, cạnh `<prefix>/bin/tre`), không có thì
/// bản trong `PATH`.
fn satellite_bin() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let bundled = exe.as_deref().and_then(Path::parent).and_then(Path::parent).map(|prefix| prefix.join("lib/tre/xwayland-satellite"));
    bundled.filter(|p| p.is_file()).or_else(|| platform::path::find_in_path("xwayland-satellite"))
}

/// Bản xwayland-satellite này nhận `-listenfd` (lệnh thử của nó, như niri hỏi).
fn supports_listenfd(bin: &Path) -> bool {
    Command::new(bin)
        .arg("--test-listenfd-support")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Cách cũ: mở xwayland-satellite ngay, trên số DISPLAY trống đầu tiên; nó tự mở socket.
fn start_now(state: &mut Comp, bin: &Path) {
    let free = |n: &u32| {
        !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() && !Path::new(&format!("/tmp/.X{n}-lock")).exists()
    };
    let display = format!(":{}", DISPLAYS.clone().find(free).unwrap_or(DISPLAYS.start));
    match state.launcher.spawn(Command::new(bin).arg(&display)) {
        Ok(pid) => {
            // An toàn: chương trình vẫn chỉ có một luồng.
            unsafe { std::env::set_var("DISPLAY", &display) };
            state.xwayland_pid = Some(pid);
            state.x11_started(false);
        }
        Err(e) => eprintln!("Không chạy được xwayland-satellite: {e}"),
    }
}

impl Comp {
    /// Có app X11 đang chờ ở socket thứ `fired`: mở xwayland-satellite với mọi socket, và thôi theo
    /// dõi chúng (giờ nó nhận kết nối). Mở không được thì đóng socket: app X11 báo lỗi ngay thay vì
    /// chờ mãi.
    fn x11_client_waiting(&mut self, fired: usize) -> PostAction {
        let Some(x) = &self.xwayland else { return PostAction::Remove };
        if self.xwayland_pid.is_none() {
            eprintln!("App X11 kết nối tới {}: mở xwayland-satellite.", x.socket.display());
            match self.launcher.spawn(&mut satellite_command(&x.bin, &x.socket.display(), x.socket.fds())) {
                Ok(pid) => self.xwayland_pid = Some(pid),
                Err(e) => {
                    eprintln!("Không chạy được xwayland-satellite ({e}): app X11 sẽ không chạy được.");
                    for (i, token) in x.watches.iter().enumerate() {
                        if i != fired {
                            self.loop_handle.remove(*token);
                        }
                    }
                    self.xwayland = None;
                    return PostAction::Remove;
                }
            }
            self.x11_started(true);
        }
        let Some(x) = &self.xwayland else { return PostAction::Remove };
        for (i, token) in x.watches.iter().enumerate() {
            if i != fired {
                self.loop_handle.disable(token).ok();
            }
        }
        PostAction::Disable
    }

    /// Đồng hồ mỗi giây gọi: xwayland-satellite đã thoát thì chờ app X11 kế tiếp.
    pub fn xwayland_check(&mut self) {
        let Some(pid) = self.xwayland_pid else { return };
        if !self.launcher.has_exited(pid) {
            return;
        }
        self.xwayland_pid = None;
        // Mở theo cách cũ (không có socket chờ) thì không mở lại, như trước.
        let Some(x) = &self.xwayland else { return };
        eprintln!("xwayland-satellite đã thoát: mở lại khi có app X11 kết nối.");
        for token in &x.watches {
            if let Err(e) = self.loop_handle.enable(token) {
                eprintln!("Không theo dõi lại được socket X11: {e}");
            }
        }
    }

    /// X server vừa mở: chép tài nguyên Xft (thiết lập chữ của phiên) vào, rồi bảo fcitx5 nối vào nếu
    /// nó được mở không kèm `DISPLAY` (`tell_fcitx`). Chạy sau `xrdb`, lệnh chờ tới khi X nhận kết
    /// nối: fcitx5 nối vào X là chờ X trả lời, trong lúc đó không gõ được.
    fn x11_started(&mut self, tell_fcitx: bool) {
        let xrdb = self.text_settings.as_ref().filter(|_| platform::path::program_exists("xrdb")).map(|s| s.xrdb_command());
        let busctl = tell_fcitx && platform::path::program_exists("busctl");
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let Some(script) = x11_started_script(xrdb, busctl, &display) else { return };
        if let Err(e) = self.launcher.spawn(&mut crate::ports::shell(&script)) {
            eprintln!("Không chép được thiết lập sang X server: {e}");
        }
    }
}

/// Lệnh chạy khi X server vừa mở (xem `Comp::x11_started`); không có gì để làm thì `None`. fcitx5
/// không chạy thì thôi: không để D-Bus tự mở nó (người dùng có thể đã tắt).
fn x11_started_script(xrdb: Option<String>, busctl: bool, display: &str) -> Option<String> {
    let fcitx = busctl.then(|| {
        format!("busctl --user --auto-start=no call org.fcitx.Fcitx5 /controller org.fcitx.Fcitx.Controller1 OpenX11Connection s '{display}' >/dev/null 2>&1")
    });
    let parts: Vec<String> = xrdb.into_iter().chain(fcitx).collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Lệnh mở xwayland-satellite trên các socket đã mở: `-listenfd` cho từng socket, và trong tiến trình
/// con bỏ cờ đóng-khi-exec của chúng để nó nhận được.
fn satellite_command(bin: &Path, display: &str, fds: Vec<RawFd>) -> Command {
    let mut cmd = Command::new(bin);
    cmd.arg(display);
    for fd in &fds {
        cmd.arg("-listenfd").arg(fd.to_string());
    }
    // An toàn: fcntl là lời gọi hệ thống, dùng được giữa fork và exec; vòng lặp không cấp phát.
    unsafe {
        cmd.pre_exec(move || {
            for &fd in &fds {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    cmd
}

/// Socket X11 đã mở cùng tệp khoá của số DISPLAY; bỏ đi (compositor thoát) thì xoá các tệp.
pub struct X11Socket {
    display: u32,
    /// Bản trừu tượng (nếu có) rồi bản tệp.
    listeners: Vec<UnixListener>,
    lock_path: PathBuf,
    socket_path: PathBuf,
}

impl X11Socket {
    /// Giữ số DISPLAY trống đầu tiên trong `tmp` (thật: `/tmp`) và mở socket của nó. `abstract_ns`: mở
    /// thêm socket trong không gian tên trừu tượng (app X11 trên Linux thử nó trước).
    pub fn open(tmp: &Path, abstract_ns: bool) -> io::Result<Self> {
        let dir = tmp.join(".X11-unix");
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o1777))?;
        }
        for n in DISPLAYS {
            let lock_path = tmp.join(format!(".X{n}-lock"));
            let Ok(mut lock) = take_lock(&lock_path) else { continue };
            let socket_path = dir.join(format!("X{n}"));
            match lock.write_all(lock_content(std::process::id()).as_bytes()).and_then(|()| bind(&socket_path, abstract_ns)) {
                Ok(listeners) => return Ok(Self { display: n, listeners, lock_path, socket_path }),
                // Có X server khác ở số này (socket trừu tượng đang dùng): thử số sau.
                Err(_) => {
                    let _ = std::fs::remove_file(&lock_path);
                }
            }
        }
        Err(io::Error::other("không còn số DISPLAY trống"))
    }

    /// Giá trị của `DISPLAY`, như `:1`.
    pub fn display(&self) -> String {
        format!(":{}", self.display)
    }

    fn fds(&self) -> Vec<RawFd> {
        self.listeners.iter().map(AsRawFd::as_raw_fd).collect()
    }
}

impl Drop for X11Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// Mở socket của một số DISPLAY đã giữ tệp khoá: bản trừu tượng trước (đang có X server khác dùng thì
/// báo lỗi), rồi bản tệp. Tệp socket còn sót là của X server đã chết: xoá.
fn bind(socket_path: &Path, abstract_ns: bool) -> io::Result<Vec<UnixListener>> {
    let mut listeners = Vec::new();
    if abstract_ns {
        let name = SocketAddr::from_abstract_name(socket_path.as_os_str().as_bytes())?;
        listeners.push(UnixListener::bind_addr(&name)?);
    }
    let _ = std::fs::remove_file(socket_path);
    listeners.push(UnixListener::bind(socket_path)?);
    Ok(listeners)
}

/// Nội dung tệp khoá theo lệ của X: mã tiến trình căn phải 10 ký tự, rồi xuống dòng.
fn lock_content(pid: u32) -> String {
    format!("{pid:>10}\n")
}

/// Tệp khoá của X server đã chết: mã tiến trình trong đó không còn chạy. Tệp rỗng hay chưa ghi xong
/// thì coi như còn sống.
fn lock_is_stale(content: &str, alive: impl Fn(i32) -> bool) -> bool {
    content.trim().parse::<i32>().is_ok_and(|pid| pid > 0 && !alive(pid))
}

fn pid_alive(pid: i32) -> bool {
    // An toàn: kill với tín hiệu 0 chỉ hỏi tiến trình còn chạy không, không gửi gì.
    (unsafe { libc::kill(pid, 0) } == 0) || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Tạo tệp khoá; đã có tệp mà là của X server đã chết thì xoá rồi tạo lại.
fn take_lock(path: &Path) -> io::Result<File> {
    let create = || OpenOptions::new().write(true).create_new(true).mode(0o444).open(path);
    match create() {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if !lock_is_stale(&std::fs::read_to_string(path).unwrap_or_default(), pid_alive) {
                return Err(e);
            }
            std::fs::remove_file(path)?;
            create()
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_file_like_x() {
        assert_eq!(lock_content(1234), "      1234\n");
        assert!(lock_is_stale("      1234\n", |_| false));
        assert!(!lock_is_stale("      1234\n", |_| true));
        assert!(!lock_is_stale("", |_| false), "đang ghi dở");
        assert!(!lock_is_stale("rác", |_| false));
        assert!(pid_alive(std::process::id() as i32));
    }

    #[test]
    fn satellite_gets_every_socket() {
        let cmd = satellite_command(Path::new("/usr/bin/xwayland-satellite"), ":3", vec![7, 8]);
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, [":3", "-listenfd", "7", "-listenfd", "8"]);
    }

    #[test]
    fn xrdb_first_then_fcitx_joins_x() {
        let script = x11_started_script(Some("xrdb-loop".into()), true, ":1").unwrap();
        let (xrdb, fcitx) = script.split_once("; ").unwrap();
        assert_eq!(xrdb, "xrdb-loop");
        assert!(fcitx.starts_with("busctl --user --auto-start=no call org.fcitx.Fcitx5 /controller"));
        assert!(fcitx.contains("OpenX11Connection s ':1'"));
        assert_eq!(x11_started_script(Some("xrdb-loop".into()), false, ":1").as_deref(), Some("xrdb-loop"));
        assert_eq!(x11_started_script(None, false, ":1"), None);
    }

    #[test]
    fn takes_the_first_free_display_and_cleans_up() {
        let tmp = std::env::temp_dir().join(format!("tre-x11-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // :1 của X server còn chạy (chính tiến trình test), :2 của X server đã chết, kèm socket sót lại.
        std::fs::write(tmp.join(".X1-lock"), lock_content(std::process::id())).unwrap();
        std::fs::write(tmp.join(".X2-lock"), lock_content(i32::MAX as u32)).unwrap();
        std::fs::create_dir_all(tmp.join(".X11-unix")).unwrap();
        std::fs::write(tmp.join(".X11-unix/X2"), "").unwrap();

        let first = X11Socket::open(&tmp, false).unwrap();
        assert_eq!(first.display(), ":2");
        assert_eq!(std::fs::read_to_string(tmp.join(".X2-lock")).unwrap(), lock_content(std::process::id()));
        // App X11 kết nối được ngay, dù chưa có ai nhận.
        assert!(std::os::unix::net::UnixStream::connect(tmp.join(".X11-unix/X2")).is_ok());
        let second = X11Socket::open(&tmp, false).unwrap();
        assert_eq!(second.display(), ":3");
        assert_eq!(second.fds().len(), 1);

        drop(first);
        assert!(!tmp.join(".X2-lock").exists());
        assert!(!tmp.join(".X11-unix/X2").exists());
        assert!(tmp.join(".X1-lock").exists(), "không đụng tới khoá của X server khác");
        drop(second);
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
