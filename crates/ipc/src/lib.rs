//! Giao thức giữa compositor và thanh bar.
//!
//! Compositor mở một Unix socket, đặt đường dẫn vào biến môi trường [`ENV`] cho các chương trình
//! nó khởi chạy. Mỗi tin là một dòng JSON:
//!
//! - compositor → bar: [`State`], gửi ngay khi bar kết nối và mỗi khi có thay đổi; [`KeyPress`]
//!   khi bấm phím âm lượng / độ sáng / phát nhạc (bar lo việc đổi mức và hiện bảng mức); [`Toggle`]
//!   khi bấm phím Super một mình (bar mở/đóng menu ứng dụng). Các loại tin không lẫn được với
//!   nhau; bar cũ không hiểu loại mới thì bỏ qua.
//! - bar → compositor: [`Command`].

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Biến môi trường chứa đường dẫn socket.
pub const ENV: &str = "LINUX_DISTRO_SOCKET";

/// Trạng thái để thanh bar vẽ.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Desktop đang xem: 1, 2 hoặc 3.
    pub desk: u8,
    /// Mọi cửa sổ, theo thứ tự hiển thị trong từng desktop.
    pub windows: Vec<WindowInfo>,
    /// Cửa sổ đang chọn ở desktop đang xem.
    pub focused: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    /// Desktop chứa cửa sổ: 1, 2 hoặc 3.
    pub desk: u8,
    /// Cửa sổ tự do (Desktop 3) đang thu nhỏ: bar vẽ mờ, bấm tab để hiện lại.
    #[serde(default)]
    pub minimized: bool,
    /// Tiến trình của app (theo kết nối Wayland; app X11 thì là của xwayland-satellite).
    #[serde(default)]
    pub pid: Option<u32>,
}

impl State {
    /// Cửa sổ của desktop đang xem.
    pub fn current(&self) -> impl Iterator<Item = &WindowInfo> {
        self.windows.iter().filter(move |w| w.desk == self.desk)
    }

    pub fn count(&self, desk: u8) -> usize {
        self.windows.iter().filter(|w| w.desk == desk).count()
    }
}

/// Phím âm lượng, độ sáng và phát nhạc trên bàn phím.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
    /// Phát / tạm dừng (XF86AudioPlay).
    PlayPause,
    Pause,
    Stop,
    Next,
    Previous,
    /// Tua tới / lui (XF86AudioForward, XF86AudioRewind).
    SeekForward,
    SeekBackward,
}

impl MediaKey {
    /// Giữ phím thì lặp lại: tăng giảm âm lượng, độ sáng, tua. Bật/tắt tiếng, phát/dừng, bài
    /// tiếp/trước thì không (giữ phím bài tiếp mà nhảy liền chục bài thì khó chịu).
    pub fn repeats(self) -> bool {
        matches!(
            self,
            MediaKey::VolumeUp
                | MediaKey::VolumeDown
                | MediaKey::BrightnessUp
                | MediaKey::BrightnessDown
                | MediaKey::SeekForward
                | MediaKey::SeekBackward
        )
    }
}

/// Compositor báo bar: vừa bấm (hoặc đang giữ) một phím âm lượng / độ sáng.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    pub key: MediaKey,
    /// Có giữ Shift: bước nhỏ.
    #[serde(default)]
    pub fine: bool,
}

/// Phần giao diện của bar mà compositor bảo mở/đóng.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarSurface {
    /// Menu ứng dụng.
    Launcher,
}

/// Compositor báo bar: mở (hoặc đóng, nếu đang mở) một phần giao diện.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toggle {
    pub toggle: BarSurface,
}

/// Lệnh thanh bar gửi cho compositor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Chuyển sang desktop 1, 2 hoặc 3.
    Desk { desk: u8 },
    /// Chọn một cửa sổ.
    Activate { id: u64 },
    /// Xin app đóng một cửa sổ.
    Close { id: u64 },
    /// Mở terminal.
    Terminal,
    /// Khoá màn hình.
    Lock,
    /// Thoát phiên (đăng xuất).
    Quit,
    /// Chạy một app (từ menu ứng dụng): lệnh chạy qua `sh -c`; `terminal`: chạy trong terminal.
    /// `app_ids`: tên nhận dạng app (tên file .desktop, StartupWMClass, tên chương trình) để
    /// compositor nhận ra cửa sổ của nó: app chỉ chạy một bản (Slack…) đang mở thì nhảy về cửa sổ đó.
    Launch {
        command: String,
        terminal: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        app_ids: Vec<String>,
    },
    /// Bấm biểu tượng của app ở khay: chọn cửa sổ của tiến trình `pid` (sang desktop chứa nó).
    FocusPid { pid: u32 },
}

/// Đường dẫn socket cho một phiên Wayland, ví dụ `$XDG_RUNTIME_DIR/linux-distro-wayland-1.sock`.
pub fn socket_path(wayland_display: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join(format!("linux-distro-{wayland_display}.sock"))
}

/// Mã hoá một tin thành một dòng JSON, có dấu xuống dòng ở cuối.
pub fn encode<T: Serialize>(msg: &T) -> String {
    let mut s = serde_json::to_string(msg).expect("tin IPC luôn mã hoá được");
    s.push('\n');
    s
}

/// Giải mã một dòng. Dòng hỏng thì trả về `None` (bỏ qua, không làm sập chương trình).
pub fn decode<T: DeserializeOwned>(line: &str) -> Option<T> {
    serde_json::from_str(line.trim()).ok()
}

/// Gom các byte đọc được thành từng dòng hoàn chỉnh; phần dòng dở dang giữ lại cho lần sau.
#[derive(Default, Debug)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            lines.push(String::from_utf8_lossy(&line[..line.len() - 1]).into_owned());
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trip() {
        let s = State {
            desk: 2,
            windows: vec![
                WindowInfo { id: 1, title: "Nguyễn – foot".into(), app_id: "foot".into(), desk: 2, minimized: false, pid: Some(42) },
                WindowInfo { id: 2, title: "Ghi chú".into(), app_id: "notes".into(), desk: 1, minimized: false, pid: None },
                WindowInfo { id: 3, title: "Tệp".into(), app_id: "nautilus".into(), desk: 3, minimized: true, pid: None },
            ],
            focused: Some(1),
        };
        let line = encode(&s);
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        assert_eq!(decode::<State>(&line), Some(s.clone()));
        assert_eq!(s.current().map(|w| w.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(s.count(1), 1);
        assert_eq!(s.count(3), 1);
        // Tin từ compositor cũ (chưa có trường minimized) vẫn đọc được.
        let old: WindowInfo = decode(r#"{"id":4,"title":"t","app_id":"a","desk":2}"#).expect("đọc được");
        assert!(!old.minimized);
        assert_eq!(old.pid, None);
    }

    #[test]
    fn command_format_is_readable() {
        assert_eq!(encode(&Command::Desk { desk: 1 }), "{\"cmd\":\"desk\",\"desk\":1}\n");
        assert_eq!(encode(&Command::Terminal), "{\"cmd\":\"terminal\"}\n");
        assert_eq!(encode(&Command::Lock), "{\"cmd\":\"lock\"}\n");
        assert_eq!(encode(&Command::Quit), "{\"cmd\":\"quit\"}\n");
        assert_eq!(decode::<Command>("{\"cmd\":\"close\",\"id\":7}"), Some(Command::Close { id: 7 }));
        assert_eq!(decode::<Command>("rác"), None);
    }

    #[test]
    fn key_press_and_state_lines_do_not_mix() {
        let k = KeyPress { key: MediaKey::VolumeUp, fine: true };
        let line = encode(&k);
        assert_eq!(line, "{\"key\":\"volume_up\",\"fine\":true}\n");
        assert_eq!(decode::<KeyPress>(&line), Some(k));
        // Bar đọc thử từng loại: dòng phím không phải State, dòng State không phải phím.
        assert_eq!(decode::<State>(&line), None);
        let state = encode(&State { desk: 1, ..Default::default() });
        assert_eq!(decode::<KeyPress>(&state), None);
        assert!(MediaKey::BrightnessDown.repeats() && !MediaKey::MicMute.repeats());
        assert!(MediaKey::SeekForward.repeats() && !MediaKey::Next.repeats() && !MediaKey::PlayPause.repeats());
        assert_eq!(encode(&KeyPress { key: MediaKey::PlayPause, fine: false }), "{\"key\":\"play_pause\",\"fine\":false}\n");
    }

    #[test]
    fn toggle_and_launch_messages() {
        let t = Toggle { toggle: BarSurface::Launcher };
        assert_eq!(encode(&t), "{\"toggle\":\"launcher\"}\n");
        assert_eq!(decode::<Toggle>(&encode(&t)), Some(t));
        assert_eq!(decode::<KeyPress>(&encode(&t)), None);
        assert_eq!(decode::<State>(&encode(&t)), None);
        let l = Command::Launch { command: "konsole".into(), terminal: false, app_ids: Vec::new() };
        assert_eq!(encode(&l), "{\"cmd\":\"launch\",\"command\":\"konsole\",\"terminal\":false}\n");
        assert_eq!(decode::<Command>(&encode(&l)), Some(l));
        let l = Command::Launch { command: "slack".into(), terminal: false, app_ids: vec!["slack".into(), "Slack".into()] };
        assert_eq!(decode::<Command>(&encode(&l)), Some(l));
        let f = Command::FocusPid { pid: 42 };
        assert_eq!(encode(&f), "{\"cmd\":\"focus_pid\",\"pid\":42}\n");
        assert_eq!(decode::<Command>(&encode(&f)), Some(f));
    }

    #[test]
    fn line_buffer_splits_and_keeps_partial() {
        let mut b = LineBuffer::default();
        assert_eq!(b.push(b"{\"a\":1}\n{\"b\""), vec!["{\"a\":1}".to_string()]);
        assert_eq!(b.push(b":2}\n"), vec!["{\"b\":2}".to_string()]);
        assert!(b.push(b"").is_empty());
    }
}
