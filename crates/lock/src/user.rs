//! Người dùng đang đăng nhập: tên đăng nhập và tên hiển thị.

/// Tên đăng nhập (để kiểm tra mật khẩu) và tên hiển thị (họ tên trong /etc/passwd nếu có).
pub fn current_user() -> (String, String) {
    // An toàn: getpwuid trả về con trỏ tới vùng nhớ tĩnh của libc; chỉ đọc ngay ở đây.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            let login = std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
            let full = if (*pw).pw_gecos.is_null() {
                String::new()
            } else {
                let gecos = std::ffi::CStr::from_ptr((*pw).pw_gecos).to_string_lossy();
                gecos.split(',').next().unwrap_or("").trim().to_string()
            };
            let display = if full.is_empty() { login.clone() } else { full };
            return (login, display);
        }
    }
    let login = std::env::var("USER").unwrap_or_else(|_| "user".into());
    (login.clone(), login)
}
