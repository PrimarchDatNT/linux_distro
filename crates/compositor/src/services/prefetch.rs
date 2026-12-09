//! Báo `tre-prefetch` (đọc trước theo từng app, crates/prefetch/src/apps.rs) mỗi lần mở app từ menu
//! ứng dụng: một dòng `launch PID APP` vào socket của nó. Lần đầu nó ghi lại các file app đọc, các lần
//! sau đọc trước chúng theo thứ tự trên đĩa (máy dùng ổ cứng quay). Không chờ gì: socket không có, đầy
//! hay dịch vụ chưa chạy thì thôi, app vẫn mở như thường.

/// Socket của `tre-prefetch-apps.socket` (crates/prefetch/src/apps.rs ghi cùng đường dẫn).
#[cfg(target_os = "linux")]
const SOCKET: &[u8] = b"/run/tre-prefetch.sock";

/// Dòng tin cho app `app` (tên file .desktop, không có `.desktop`) ở tiến trình `pid`. Tên rỗng hay có
/// khoảng trắng thì không gửi (dịch vụ còn tự kiểm kỹ hơn).
pub fn message(pid: u32, app: &str) -> Option<String> {
    (!app.is_empty() && !app.contains(char::is_whitespace)).then(|| format!("launch {pid} {app}\n"))
}

/// Gửi tin, không bao giờ chờ: socket không chặn, kết nối hay gửi không được ngay thì bỏ.
#[cfg(target_os = "linux")]
pub fn notify(pid: u32, app: &str) {
    let Some(msg) = message(pid, app) else { return };
    // An toàn: socket của riêng hàm này, đóng trước khi ra; địa chỉ là struct của mình, đường dẫn ngắn
    // hơn sun_path; send đọc đúng `msg.len()` byte của chuỗi.
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return;
        }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (dst, src) in addr.sun_path.iter_mut().zip(SOCKET) {
            *dst = *src as libc::c_char;
        }
        let len = (std::mem::size_of::<libc::sa_family_t>() + SOCKET.len() + 1) as libc::socklen_t;
        if libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), len) == 0 {
            libc::send(fd, msg.as_ptr().cast(), msg.len(), libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT);
        }
        libc::close(fd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_launch_and_no_odd_names() {
        assert_eq!(message(4242, "brave-browser").as_deref(), Some("launch 4242 brave-browser\n"));
        assert_eq!(message(7, "dev.zed.Zed").as_deref(), Some("launch 7 dev.zed.Zed\n"));
        assert_eq!(message(7, ""), None);
        assert_eq!(message(7, "a b"), None);
        assert_eq!(message(7, "a\nlaunch 1 x"), None);
    }
}
