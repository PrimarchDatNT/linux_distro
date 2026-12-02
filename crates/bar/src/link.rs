//! Thanh bar nói chuyện với compositor (giao thức trong crate `ipc`: mỗi dòng một tin JSON qua Unix
//! socket): gửi lệnh (sang desktop, đóng cửa sổ, mở app…), nhận trạng thái và phím tắt.
//!
//! Phần còn lại của bar chỉ biết trait [`CompositorLink`]; bản thật là [`IpcLink`], test dùng bản ghi
//! lại lệnh.

use std::io::Write;
use std::os::unix::net::UnixStream;

/// Đường gửi lệnh tới compositor.
pub trait CompositorLink {
    /// Gửi một lệnh (mất kết nối thì thôi, không gửi lại).
    fn send(&mut self, cmd: ipc::Command);

    /// Còn kết nối với compositor.
    fn connected(&self) -> bool;

    /// Chạy lệnh qua `sh -c` ngay trong bar, không chờ (khi không có compositor, ví dụ chạy thử
    /// bar trên một desktop khác).
    fn run_locally(&mut self, command: &str) {
        if let Err(e) = std::process::Command::new("sh").args(["-c", command]).spawn() {
            eprintln!("Không chạy được {command}: {e}");
        }
    }

    /// Mở một lệnh: nhờ compositor chạy (app là con của compositor, có mã kích hoạt để đưa cửa sổ
    /// đang có ra trước); không có compositor thì tự chạy.
    fn launch(&mut self, command: String, terminal: bool, app_ids: Vec<String>) {
        if self.connected() {
            self.send(ipc::Command::Launch { command, terminal, app_ids });
        } else {
            self.run_locally(&command);
        }
    }
}

/// Kết nối thật qua Unix socket.
#[derive(Default)]
pub struct IpcLink {
    stream: Option<UnixStream>,
}

impl CompositorLink for IpcLink {
    fn send(&mut self, cmd: ipc::Command) {
        if let Some(stream) = &mut self.stream {
            if stream.write_all(ipc::encode(&cmd).as_bytes()).is_err() {
                eprintln!("Mất kết nối với compositor.");
                self.stream = None;
            }
        }
    }

    fn connected(&self) -> bool {
        self.stream.is_some()
    }
}

/// Tin từ compositor.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum FromCompositor {
    State(ipc::State),
    Key(ipc::KeyPress),
    Toggle(ipc::Toggle),
    /// Trả lời `Command::Outputs` (trang Display).
    Outputs(Vec<ipc::OutputInfo>),
    /// Trả lời lệnh đổi / giữ / quay lại chế độ màn hình.
    Configure(ipc::ConfigureResult),
}

/// Giải mã một dòng compositor gửi.
pub fn decode(line: &str) -> Option<FromCompositor> {
    if let Some(press) = ipc::decode::<ipc::KeyPress>(line) {
        Some(FromCompositor::Key(press))
    } else if let Some(t) = ipc::decode::<ipc::Toggle>(line) {
        Some(FromCompositor::Toggle(t))
    } else if let Some(r) = ipc::decode::<ipc::OutputsReply>(line) {
        Some(FromCompositor::Outputs(r.outputs))
    } else if let Some(r) = ipc::decode::<ipc::ConfigureReply>(line) {
        Some(FromCompositor::Configure(r.configure))
    } else {
        ipc::decode::<ipc::State>(line).map(FromCompositor::State)
    }
}

/// Kết nối tới compositor. Một luồng riêng đọc từng dòng và chuyển vào vòng lặp chính qua kênh.
#[cfg(target_os = "linux")]
pub fn connect() -> (IpcLink, Option<smithay_client_toolkit::reexports::calloop::channel::Channel<FromCompositor>>) {
    use std::io::{BufRead, BufReader};

    use smithay_client_toolkit::reexports::calloop::channel;

    let Some(path) = ipc::discover() else {
        eprintln!("Không biết socket của compositor ({} chưa đặt): bar chạy không có danh sách cửa sổ.", ipc::ENV);
        return (IpcLink::default(), None);
    };
    let stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Không kết nối được {}: {e}. Bar chạy không có danh sách cửa sổ.", path.display());
            return (IpcLink::default(), None);
        }
    };
    let Ok(reader) = stream.try_clone() else { return (IpcLink { stream: Some(stream) }, None) };
    let (tx, rx) = channel::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            let Some(msg) = decode(&line) else { continue };
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    (IpcLink { stream: Some(stream) }, Some(rx))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};

    use super::*;

    /// Ghi lại lệnh thay vì gửi đi.
    #[derive(Default)]
    struct Recording {
        sent: Vec<ipc::Command>,
        local: Vec<String>,
        connected: bool,
    }

    impl CompositorLink for Recording {
        fn send(&mut self, cmd: ipc::Command) {
            self.sent.push(cmd);
        }

        fn connected(&self) -> bool {
            self.connected
        }

        fn run_locally(&mut self, command: &str) {
            self.local.push(command.into());
        }
    }

    #[test]
    fn launch_goes_through_the_compositor_when_connected() {
        let mut link = Recording { connected: true, ..Default::default() };
        link.launch("slack".into(), false, vec!["slack".into()]);
        assert_eq!(link.sent, [ipc::Command::Launch { command: "slack".into(), terminal: false, app_ids: vec!["slack".into()] }]);
        let mut alone = Recording::default();
        alone.launch("htop".into(), true, vec![]);
        assert!(alone.sent.is_empty());
        assert_eq!(alone.local, ["htop"], "không có compositor thì tự chạy");
    }

    #[test]
    fn ipc_link_writes_lines_and_notices_a_closed_socket() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut link = IpcLink { stream: Some(a) };
        link.send(ipc::Command::Desk { desk: 3 });
        let mut line = String::new();
        BufReader::new(b.try_clone().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(ipc::decode::<ipc::Command>(&line), Some(ipc::Command::Desk { desk: 3 }));
        drop(b);
        // Ghi vào socket đã đóng: lần đầu có thể còn lọt vào bộ đệm, lần sau thì lỗi.
        for _ in 0..3 {
            link.send(ipc::Command::Desk { desk: 1 });
        }
        assert!(!link.connected());
    }

    #[test]
    fn lines_from_the_compositor_are_decoded() {
        assert!(matches!(decode(&ipc::encode(&ipc::State::default())), Some(FromCompositor::State(_))));
        assert!(matches!(decode(&ipc::encode(&ipc::OutputsReply::default())), Some(FromCompositor::Outputs(_))));
        let reply = ipc::ConfigureReply { configure: ipc::ConfigureResult { ok: true, message: String::new(), confirm_secs: Some(15) } };
        assert!(matches!(decode(&ipc::encode(&reply)), Some(FromCompositor::Configure(r)) if r.confirm_secs == Some(15)));
        assert!(decode("không phải JSON").is_none());
    }
}
