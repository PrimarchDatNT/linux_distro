//! `lock --check`: thử mật khẩu trong terminal (qua PAM), không khoá gì.

/// Đọc một dòng từ terminal mà không hiện chữ đang gõ.
#[cfg(target_os = "linux")]
fn read_hidden_line() -> String {
    use std::io::BufRead;
    // An toàn: termios là struct C thuần, tcgetattr điền đầy đủ trước khi dùng.
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let tty = unsafe { libc::tcgetattr(0, &mut term) } == 0;
    if tty {
        let mut quiet = term;
        quiet.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
    }
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    if tty {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
        eprintln!();
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    line
}

/// `--check`: thử mật khẩu qua đúng đường PAM của màn khoá, để chắc chắn mở được trước khi khoá thật.
#[cfg(target_os = "linux")]
pub fn check_password() {
    let (login, _) = crate::user::current_user();
    eprint!("Password for {login} (hidden): ");
    let mut password = read_hidden_line();
    let result = crate::pam::authenticate(&login, &password);
    // Xoá trắng mật khẩu ngay sau khi kiểm tra.
    platform::secret::wipe_string(&mut password);
    match result {
        Ok(()) => println!("Correct password: the lock screen will unlock."),
        Err(e) => {
            println!("Could not unlock: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn check_password() {
    eprintln!("--check chỉ chạy trên Linux (cần PAM).");
    std::process::exit(1);
}
