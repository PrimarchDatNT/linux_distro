//! Màn hình đăng nhập của distro (`tre-greeter`), cho greetd.
//!
//! greetd chạy `tre-greeter-session` bằng tài khoản `greeter`; script đó mở compositor ở chế độ màn
//! hình đăng nhập (`tre --greeter /usr/bin/tre-greeter`), compositor mở chương trình này. Người dùng
//! chọn tài khoản, phiên (TRE, Plasma…), gõ mật khẩu; greetd kiểm tra qua PAM, chương trình này thoát,
//! compositor thoát theo, greetd mở phiên. Vẽ bằng CPU với `textrender`, giống màn khoá.
//!
//! ```sh
//! tre-greeter                          # chạy thật (cần GREETD_SOCK và một compositor Wayland)
//! tre-greeter --list                   # người dùng và phiên mà màn hình sẽ cho chọn
//! tre-greeter --preview dn.png [--width 1366] [--height 768] [--scale 1] [--state idle|typing|checking|finger|empty|wrong|problem|confirm] [--many]
//! ```

// Ngoài Linux chỉ có bản xem trước: phần dùng cho bản chạy thật không được gọi tới.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(target_os = "linux")]
mod app;
mod draw;
mod greetd;
mod memory;
mod sessions;
mod users;

/// Script chạy lệnh của phiên qua shell đăng nhập của người dùng (đọc /etc/profile, ~/.profile,
/// ~/.zprofile…) như các màn hình đăng nhập khác (gói cài kèm, `packaging/tre-login-shell`).
pub const LOGIN_SHELL: &str = "/usr/lib/tre/login-shell";

/// Enter lần đầu khi chưa gõ mật khẩu: chỉ hiện câu này. Enter lần nữa mới đăng nhập với mật khẩu rỗng
/// (tài khoản không mật khẩu, máy quét vân tay), vì nếu tài khoản có mật khẩu thì pam_faillock tính đó
/// là một lần sai.
pub const EMPTY_PASSWORD_HINT: &str = "Press Enter again to log in without a password";

/// File trong `XDG_RUNTIME_DIR` báo đã đăng nhập xong (xem `packaging/tre-greeter-session`).
pub const DONE_FILE: &str = "tre-greeter.done";

/// Lệnh gửi greetd để mở `session`: qua `LOGIN_SHELL` nếu máy có script đó.
pub fn session_command(session: &sessions::Session, has_login_shell: bool) -> Vec<String> {
    let wrapper = has_login_shell.then(|| LOGIN_SHELL.to_string());
    wrapper.into_iter().chain(session.cmd.iter().cloned()).collect()
}

/// Người dùng và phiên chọn sẵn lúc mở: lần đăng nhập trước, không thì người đầu tiên và TRE.
pub fn initial_choice(users: &[users::User], sessions: &[sessions::Session], memory: &memory::Memory) -> (usize, usize) {
    let user = memory.user.as_ref().and_then(|u| users.iter().position(|x| &x.login == u)).unwrap_or(0);
    let session = memory.session.as_ref().and_then(|s| sessions.iter().position(|x| &x.id == s)).unwrap_or(0);
    (user, session)
}

fn list() {
    println!("Người dùng:");
    for u in users::load() {
        println!("  {} ({})", u.login, u.name);
    }
    println!("Phiên:");
    for s in sessions::load() {
        println!("  {} [{}]: {}", s.name, s.id, s.cmd.join(" "));
    }
    let m = memory::Memory::load();
    println!("Lần trước: người dùng {:?}, phiên {:?}", m.user, m.session);
}

fn preview(path: &str, width: u32, height: u32, scale: f32, state: &str, many: bool) {
    let Some(mut fonts) = draw::Fonts::load() else {
        eprintln!("Không tìm thấy font để vẽ.");
        std::process::exit(1);
    };
    let (status, typed, confirm) = match state {
        "idle" => (draw::Status::Idle, 0, None),
        "typing" => (draw::Status::Typing, 9, None),
        "checking" => (draw::Status::Checking(None), 9, None),
        "finger" => (draw::Status::Checking(Some("Place your finger on the fingerprint reader".into())), 0, None),
        "empty" => (draw::Status::Hint(crate::EMPTY_PASSWORD_HINT.into()), 0, None),
        "wrong" => (draw::Status::Wrong { attempts: 2, message: None }, 0, None),
        "problem" => (draw::Status::Problem("Could not start the session: tre-session not found".into()), 0, None),
        "confirm" => (draw::Status::Idle, 0, Some(draw::Power::ShutDown)),
        other => {
            eprintln!("--state cần idle, typing, checking, finger, empty, wrong, problem hoặc confirm, nhận được {other}");
            std::process::exit(2);
        }
    };
    let users = users::load();
    let sessions = sessions::load();
    let name = users.first().map_or("User", |u| u.name.as_str());
    let session = sessions.first().map_or("TRE", |s| s.name.as_str());
    let view = draw::View {
        time: &platform::time::clock(),
        date: &platform::time::today(),
        name,
        many_users: many || users.len() > 1,
        session,
        many_sessions: many || sessions.len() > 1,
        typed,
        status: &status,
        caps_lock: state == "wrong",
        hover: (state == "idle").then_some(draw::Hit::Session),
        confirm,
    };
    let (canvas, _) = draw::draw(&mut fonts, &view, width, height, scale);
    ui_kit::png::save(path, &canvas);
    println!("{path}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut preview_path = None;
    let (mut width, mut height, mut scale) = (1366u32, 768u32, 1.0f32);
    let mut state = String::from("typing");
    let mut many = false;
    let number = |v: Option<String>, name: &str| -> f32 {
        v.and_then(|v| v.parse().ok()).unwrap_or_else(|| {
            eprintln!("{name} cần một số");
            std::process::exit(2);
        })
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--preview" => preview_path = args.next(),
            "--width" => width = number(args.next(), "--width") as u32,
            "--height" => height = number(args.next(), "--height") as u32,
            "--scale" => scale = number(args.next(), "--scale"),
            "--state" => state = args.next().unwrap_or_default(),
            "--many" => many = true,
            "--list" => {
                list();
                return;
            }
            other => {
                eprintln!("Không hiểu tham số: {other}");
                std::process::exit(2);
            }
        }
    }
    if let Some(path) = preview_path {
        preview(&path, width, height, scale, &state, many);
        return;
    }
    run();
}

#[cfg(target_os = "linux")]
fn run() {
    if let Err(e) = app::run() {
        eprintln!("Màn hình đăng nhập dừng vì lỗi: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn run() {
    eprintln!("Màn hình đăng nhập chỉ chạy thật trên Linux. Trên máy này dùng: tre-greeter --preview dn.png");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_choice_is_preselected() {
        let user = |l: &str| users::User { login: l.into(), name: l.into() };
        let session = |id: &str| sessions::Session { id: id.into(), name: id.into(), cmd: vec![id.into()], desktop_names: vec![] };
        let (us, ss) = (vec![user("a"), user("b")], vec![session("tre"), session("plasma")]);
        let mem = |u: Option<&str>, s: Option<&str>| memory::Memory { user: u.map(Into::into), session: s.map(Into::into) };
        assert_eq!(initial_choice(&us, &ss, &mem(Some("b"), Some("plasma"))), (1, 1));
        assert_eq!(initial_choice(&us, &ss, &mem(None, None)), (0, 0));
        assert_eq!(initial_choice(&us, &ss, &mem(Some("đã-xoá"), Some("gnome"))), (0, 0), "không còn thì về mặc định");
        assert_eq!(initial_choice(&[], &[], &mem(Some("a"), None)), (0, 0));
    }

    #[test]
    fn sessions_start_through_the_login_shell() {
        let s = sessions::Session { id: "tre".into(), name: "TRE".into(), cmd: vec!["tre-session".into()], desktop_names: vec![] };
        assert_eq!(session_command(&s, true), [LOGIN_SHELL, "tre-session"]);
        assert_eq!(session_command(&s, false), ["tre-session"], "thiếu script thì chạy thẳng");
    }
}
