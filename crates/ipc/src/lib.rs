//! Giao thức giữa compositor và thanh bar.
//!
//! Compositor mở một Unix socket, đặt đường dẫn vào biến môi trường [`ENV`] cho các chương trình
//! nó khởi chạy. Mỗi tin là một dòng JSON:
//!
//! - compositor → bar: [`State`], gửi ngay khi bar kết nối và mỗi khi có thay đổi; [`KeyPress`]
//!   khi bấm phím âm lượng / độ sáng / phát nhạc (bar lo việc đổi mức và hiện bảng mức); [`Toggle`]
//!   khi bấm phím Super một mình (bar mở/đóng menu ứng dụng) hay Super+V (lịch sử clipboard). Các
//!   loại tin không lẫn được với nhau; bar cũ không hiểu loại mới thì bỏ qua.
//! - bar → compositor: [`Command`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Biến môi trường chứa đường dẫn socket.
pub const ENV: &str = "TRE_SOCKET";

/// Trạng thái để thanh bar vẽ.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Desktop đang xem: 1, 2 hoặc 3.
    pub desk: u8,
    /// Mọi cửa sổ, theo thứ tự hiển thị trong từng desktop.
    pub windows: Vec<WindowInfo>,
    /// Cửa sổ đang chọn ở desktop đang xem.
    pub focused: Option<u64>,
    /// Night Light (màn hình ngả vàng ban đêm).
    #[serde(default)]
    pub night_light: NightLight,
    /// Màu nhấn của theme, dạng `#41c77c` (rỗng: compositor cũ chưa báo).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accent: String,
}

/// Trạng thái Night Light để bar vẽ ô bật/tắt và trang của nó.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightLight {
    /// Compositor đổi được màu màn hình (chạy thẳng trên phần cứng, card có bảng gamma).
    pub available: bool,
    /// Người dùng đã bật.
    pub enabled: bool,
    /// Màn hình đang ngả vàng lúc này (đã bật và đang trong giờ ban đêm, kể cả lúc chuyển dần).
    pub active: bool,
    /// Nhiệt độ màu ban đêm đã chọn, độ K (thấp hơn là vàng hơn).
    pub temperature: u32,
    /// Lịch: `None` là luôn bật; có thì là giờ bắt đầu và kết thúc ban đêm hôm nay, dạng "18:00".
    pub schedule: Option<(String, String)>,
    /// Lịch theo giờ mặt trời lặn / mọc (KDE: "Sunset and sunrise").
    #[serde(default)]
    pub sun: bool,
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
    /// Lịch sử clipboard (trang của trung tâm điều khiển).
    Clipboard,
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
    /// Chuyển cửa sổ `id` sang desktop 1, 2 hoặc 3 (menu bấm phải của tab).
    MoveWindow { id: u64, desk: u8 },
    /// Thu nhỏ cửa sổ `id` (cửa sổ tự do ở Desktop 3: ẩn đi, bấm tab để hiện lại).
    Minimize { id: u64 },
    /// Mở terminal.
    Terminal,
    /// Khoá màn hình.
    Lock,
    /// Khoá màn hình rồi tắt màn hình; bấm phím hay chạm chuột thì sáng lại, hiện màn khoá. Lệnh duy
    /// nhất chạy cả khi đang khoá.
    ScreenOff,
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
    /// Bật / tắt Night Light.
    NightLight { on: bool },
    /// Đổi nhiệt độ màu ban đêm (độ K), ví dụ khi kéo thanh trượt.
    NightTemperature { kelvin: u32 },
    /// Đổi màu nhấn của theme (`#3daee9`, `3daee9`, `#3ae`): compositor ghi vào cấu hình, vẽ lại
    /// viền cửa sổ, báo mọi bar qua [`State::accent`].
    SetAccent { color: String },
    /// Hỏi số liệu hiệu năng (`tre --stats`): compositor trả [`StatsReply`] cho riêng
    /// người hỏi. `seconds`: tính khung hình trong chừng này giây gần nhất; `frames`: kèm chừng
    /// này khung hình chi tiết gần nhất.
    Stats {
        #[serde(default = "default_stats_seconds")]
        seconds: u32,
        #[serde(default)]
        frames: u32,
    },
    /// Hỏi các khung hình và lần app vẽ (commit) mới, cho `tre-perf`: compositor trả [`TraceReply`]
    /// cho riêng người hỏi. Chỉ trả mục có số thứ tự lớn hơn `frame` / `commit` (0: mọi thứ còn nhớ),
    /// mỗi lần một ít (xem [`Trace::more`]).
    Trace {
        #[serde(default)]
        frame: u64,
        #[serde(default)]
        commit: u64,
    },
    /// Hỏi danh sách màn hình và các chế độ của chúng (`tre --output`): compositor trả
    /// [`OutputsReply`] cho riêng người hỏi.
    Outputs,
    /// Đổi chế độ hiển thị và/hoặc tỉ lệ của màn hình `name` (`None`: màn hình duy nhất đang cắm).
    /// `mode`: `auto`, `preferred`, `3840x2160` hay `3840x2160@30`; `scale`: `auto`, `2`, `150%`.
    /// Đổi chế độ thì phải xác nhận ([`Command::ConfirmOutput`]) trong [`ConfigureResult::confirm_secs`]
    /// giây, không thì compositor tự quay về chế độ cũ. Trả [`ConfigureReply`] cho người hỏi.
    ConfigureOutput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<String>,
    },
    /// Giữ chế độ vừa đổi (và nhớ cho màn hình đó). Trả [`ConfigureReply`].
    ConfirmOutput,
    /// Quay lại ngay chế độ trước khi đổi (nút Revert), không chờ hết giờ. Trả [`ConfigureReply`].
    RevertOutput,
}

/// Trả lời [`Command::Outputs`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputsReply {
    pub outputs: Vec<OutputInfo>,
}

/// Một màn hình đang cắm.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputInfo {
    /// Tên cổng, ví dụ `HDMI-A-1`.
    pub name: String,
    /// Tên màn hình trong EDID (`SMART TV`, `Panasonic-TV`), rỗng nếu không có.
    pub label: String,
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub scale: f64,
    /// Cỡ thật, mm.
    pub physical_mm: (i32, i32),
    /// Các chế độ màn hình nhận (rỗng nếu backend không đổi được chế độ, như khi chạy lồng).
    pub modes: Vec<OutputMode>,
    /// TRE đang nhớ thiết lập riêng cho màn hình này.
    pub remembered: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputMode {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub preferred: bool,
    pub current: bool,
}

/// Trả lời [`Command::ConfigureOutput`] và [`Command::ConfirmOutput`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigureReply {
    pub configure: ConfigureResult,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigureResult {
    pub ok: bool,
    /// Đã làm gì, hoặc vì sao không làm được.
    pub message: String,
    /// Đổi chế độ: phải xác nhận trong chừng này giây, không thì tự quay lại.
    #[serde(default)]
    pub confirm_secs: Option<u32>,
}

fn default_stats_seconds() -> u32 {
    10
}

/// Trả lời [`Command::Trace`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TraceReply {
    pub trace: Trace,
}

/// Khung hình và lần app vẽ theo thứ tự thời gian (`tre-perf` hỏi; cũng là định dạng tệp nó lưu).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    /// Giây từ lúc compositor chạy tới lúc trả lời. Mọi mốc `t` tính từ cùng gốc đó.
    pub now: f64,
    /// Tên màn hình; [`TraceFrame::output`] là chỉ số trong danh sách này.
    pub outputs: Vec<String>,
    /// Khung đã xong (đã hiện, không đưa lên, hoặc đưa lên quá 1 giây chưa hiện), theo số thứ tự.
    pub frames: Vec<TraceFrame>,
    pub commits: Vec<TraceCommit>,
    /// Tên app của các cửa sổ có trong `commits` (cửa sổ đã đóng thì không còn).
    pub windows: Vec<TraceWindow>,
    /// Còn mục mới chưa gửi (mỗi lần trả lời có giới hạn): hỏi tiếp ngay.
    #[serde(default)]
    pub more: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TraceFrame {
    pub seq: u64,
    pub output: u8,
    /// Lúc bắt đầu vẽ (giây, cùng gốc với [`Trace::now`]).
    pub t: f64,
    /// Chu kỳ làm mới của màn hình lúc đó (ms).
    pub refresh_ms: f32,
    /// CPU dựng cảnh và đưa khung lên (ms), gồm cả chép ảnh của app lên GPU (`import_ms`).
    pub render_ms: f32,
    /// Phần chép ảnh app vẽ bằng CPU (wl_shm) lên GPU, đầu lần vẽ (ms).
    #[serde(default)]
    pub import_ms: f32,
    /// Lượng ảnh đã chép trong lần đó (KiB).
    #[serde(default)]
    pub upload_kb: u32,
    /// GPU vẽ xong khung bao lâu sau khi CPU xong (ms; không có nếu không đo được hay không phải vẽ).
    #[serde(default)]
    pub gpu_ms: Option<f32>,
    /// Đưa lên màn hình (khung có thay đổi).
    pub queued: bool,
    #[serde(default)]
    pub direct: bool,
    #[serde(default)]
    pub cursor_plane: bool,
    pub elements: u32,
    /// Từ lúc đưa lên tới lúc màn hình hiện (ms).
    #[serde(default)]
    pub latency_ms: Option<f32>,
    /// Cách khung trước bao lâu khi đang vẽ liên tục (ms).
    #[serde(default)]
    pub interval_ms: Option<f32>,
    /// Số nhịp lỡ trước khung này.
    #[serde(default)]
    pub missed: u32,
}

/// Một lần app commit (vẽ) cửa sổ `window`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TraceCommit {
    pub seq: u64,
    pub t: f64,
    pub window: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TraceWindow {
    pub id: u64,
    pub app_id: String,
    #[serde(default)]
    pub pid: Option<u32>,
}

/// Trả lời [`Command::Stats`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatsReply {
    pub stats: Stats,
}

/// Số liệu hiệu năng của compositor.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Số giây khung hình được tính (tính lùi từ lúc hỏi; ít hơn nếu compositor mới chạy).
    pub seconds: f32,
    /// Giây từ lúc compositor chạy tới lúc trả lời (để tính tốc độ vẽ của app giữa hai lần hỏi).
    pub uptime: f64,
    pub outputs: Vec<OutputStats>,
    /// Số lần app vẽ (commit) cộng dồn từ lúc compositor chạy, theo cửa sổ đang mở.
    pub commits: Vec<AppCommits>,
    /// Các lần giật gần nhất (lỡ nhịp khi đang vẽ liên tục), mới nhất trước.
    pub hitches: Vec<Hitch>,
    /// Khung hình chi tiết gần nhất, mới nhất trước (khi hỏi `frames`).
    pub frames: Vec<FrameRow>,
}

/// Số liệu khung hình của một màn hình.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputStats {
    pub name: String,
    pub refresh_hz: f32,
    /// Khung đưa lên màn hình.
    pub presented: u32,
    /// Lần vẽ mà không có gì đổi (không đưa lên).
    pub empty: u32,
    /// Khung hiện thẳng bộ đệm của app, không cần ghép (direct scanout).
    pub direct: u32,
    /// Khung dùng mặt phẳng con trỏ phần cứng.
    pub cursor_plane: u32,
    /// Số nhịp bị lỡ khi đang vẽ liên tục.
    pub missed: u32,
    /// Thời gian CPU dựng cảnh và đưa khung lên (ms), gồm chép ảnh.
    pub render_ms: Percentiles,
    /// Phần chép ảnh app vẽ bằng CPU lên GPU (ms).
    #[serde(default)]
    pub import_ms: Percentiles,
    /// Ảnh đã chép lên GPU, MB mỗi giây.
    #[serde(default)]
    pub upload_mb_s: f32,
    /// GPU vẽ xong khung bao lâu sau khi CPU xong (ms).
    #[serde(default)]
    pub gpu_ms: Percentiles,
    /// Từ lúc đưa khung lên tới lúc màn hình hiện nó (ms).
    pub latency_ms: Percentiles,
    /// Khoảng cách giữa hai khung liên tiếp khi đang vẽ liên tục (ms).
    pub interval_ms: Percentiles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Percentiles {
    pub p50: f32,
    pub p95: f32,
    pub p99: f32,
    pub max: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppCommits {
    pub id: u64,
    pub app_id: String,
    pub pid: Option<u32>,
    pub commits: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hitch {
    /// Bao nhiêu giây trước lúc hỏi.
    pub ago: f32,
    pub output: String,
    pub interval_ms: f32,
    pub render_ms: f32,
    #[serde(default)]
    pub import_ms: f32,
    #[serde(default)]
    pub gpu_ms: Option<f32>,
    pub missed: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameRow {
    /// Bao nhiêu ms trước lúc hỏi (lúc bắt đầu vẽ).
    pub ago_ms: f32,
    pub output: String,
    pub render_ms: f32,
    #[serde(default)]
    pub import_ms: f32,
    #[serde(default)]
    pub upload_kb: u32,
    #[serde(default)]
    pub gpu_ms: Option<f32>,
    /// Đã đưa lên màn hình (khung có thay đổi).
    pub queued: bool,
    pub direct: bool,
    pub cursor_plane: bool,
    pub elements: u32,
    pub latency_ms: Option<f32>,
    pub interval_ms: Option<f32>,
}

/// Đường dẫn socket cho một phiên Wayland, ví dụ `$XDG_RUNTIME_DIR/tre-wayland-1.sock`.
pub fn socket_path(wayland_display: &str) -> PathBuf {
    socket_path_from(|n| std::env::var_os(n), wayland_display)
}

fn socket_path_from(get: impl Fn(&str) -> Option<OsString>, wayland_display: &str) -> PathBuf {
    let dir = get("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join(format!("tre-{wayland_display}.sock"))
}

/// Socket của compositor mà chương trình này đang chạy bên trong (thanh bar): [`ENV`] do compositor
/// đặt cho mọi chương trình con, không có thì đoán theo `WAYLAND_DISPLAY`.
pub fn discover() -> Option<PathBuf> {
    discover_from(|n| std::env::var_os(n))
}

/// Như [`discover`], đọc biến môi trường qua `get` (để test).
pub fn discover_from(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(p) = get(ENV) {
        return Some(PathBuf::from(p));
    }
    let display = get("WAYLAND_DISPLAY")?.into_string().ok()?;
    Some(socket_path_from(get, &display))
}

/// Socket của một phiên đang chạy, cho công cụ dòng lệnh chạy từ terminal bất kỳ (`tre
/// --stats`): [`ENV`] nếu socket đó còn, không thì socket mới nhất trong `$XDG_RUNTIME_DIR`.
pub fn discover_running() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(ENV).map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    newest_socket(Path::new(&std::env::var_os("XDG_RUNTIME_DIR")?))
}

/// Socket `tre-*.sock` sửa đổi gần nhất trong `dir`.
pub fn newest_socket(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("tre-") && e.file_name().to_string_lossy().ends_with(".sock"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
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
    fn socket_is_found_from_env_then_wayland_display() {
        let env = |list: &'static [(&'static str, &'static str)]| move |n: &str| list.iter().find(|(k, _)| *k == n).map(|(_, v)| OsString::from(v));
        assert_eq!(discover_from(env(&[(ENV, "/a.sock"), ("WAYLAND_DISPLAY", "wayland-1")])), Some(PathBuf::from("/a.sock")));
        assert_eq!(
            discover_from(env(&[("WAYLAND_DISPLAY", "wayland-2"), ("XDG_RUNTIME_DIR", "/run/user/1000")])),
            Some(PathBuf::from("/run/user/1000/tre-wayland-2.sock"))
        );
        assert_eq!(discover_from(env(&[])), None);
    }

    #[test]
    fn newest_socket_in_runtime_dir() {
        let dir = std::env::temp_dir().join(format!("ipc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tre-wayland-1.sock"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("tre-wayland-2.sock"), "").unwrap();
        std::fs::write(dir.join("khac.sock"), "").unwrap();
        assert_eq!(newest_socket(&dir), Some(dir.join("tre-wayland-2.sock")));
        let _ = std::fs::remove_dir_all(&dir);
    }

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
            ..Default::default()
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
        assert_eq!(encode(&Command::ScreenOff), "{\"cmd\":\"screen_off\"}\n");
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
        assert_eq!(decode::<Command>("{\"cmd\":\"trace\"}"), Some(Command::Trace { frame: 0, commit: 0 }));
        let trace = TraceReply {
            trace: Trace {
                now: 3.5,
                outputs: vec!["HDMI-A-1".into()],
                frames: vec![TraceFrame { seq: 9, t: 3.4, refresh_ms: 16.7, render_ms: 0.4, queued: true, latency_ms: Some(6.0), ..Default::default() }],
                commits: vec![TraceCommit { seq: 4, t: 3.39, window: 7 }],
                windows: vec![TraceWindow { id: 7, app_id: "slack".into(), pid: Some(42) }],
                more: false,
            },
        };
        assert_eq!(decode::<TraceReply>(&encode(&trace)), Some(trace));
        let st = Command::Stats { seconds: 1, frames: 20 };
        assert_eq!(decode::<Command>(&encode(&st)), Some(st));
        assert_eq!(decode::<Command>("{\"cmd\":\"stats\"}"), Some(Command::Stats { seconds: 10, frames: 0 }));
        let reply = StatsReply { stats: Stats { seconds: 2.0, ..Default::default() } };
        assert_eq!(decode::<StatsReply>(&encode(&reply)), Some(reply.clone()));
        assert_eq!(decode::<State>(&encode(&reply)), None, "không lẫn với tin trạng thái");
        let f = Command::FocusPid { pid: 42 };
        assert_eq!(encode(&f), "{\"cmd\":\"focus_pid\",\"pid\":42}\n");
        assert_eq!(decode::<Command>(&encode(&f)), Some(f));
        let c = Toggle { toggle: BarSurface::Clipboard };
        assert_eq!(encode(&c), "{\"toggle\":\"clipboard\"}\n");
        let n = Command::NightLight { on: true };
        assert_eq!(encode(&n), "{\"cmd\":\"night_light\",\"on\":true}\n");
        assert_eq!(decode::<Command>(&encode(&n)), Some(n));
        let a = Command::SetAccent { color: "#3daee9".into() };
        assert_eq!(encode(&a), "{\"cmd\":\"set_accent\",\"color\":\"#3daee9\"}\n");
        assert_eq!(decode::<Command>(&encode(&a)), Some(a));
        let t = Command::NightTemperature { kelvin: 4200 };
        assert_eq!(decode::<Command>(&encode(&t)), Some(t));
    }

    #[test]
    fn night_light_state_is_optional() {
        // Compositor cũ chưa gửi night_light: bar coi như không có.
        let old: State = decode(r#"{"desk":1,"windows":[],"focused":null}"#).expect("đọc được");
        assert_eq!(old.night_light, NightLight::default());
        let s = State {
            desk: 3,
            night_light: NightLight {
                available: true,
                enabled: true,
                active: false,
                temperature: 4500,
                schedule: Some(("18:00".into(), "06:00".into())),
                sun: false,
            },
            ..Default::default()
        };
        assert_eq!(decode::<State>(&encode(&s)), Some(s));
    }

    #[test]
    fn output_messages() {
        let cmd = Command::ConfigureOutput { name: None, mode: Some("3840x2160@30".into()), scale: Some("2".into()) };
        let line = encode(&cmd);
        assert_eq!(line, "{\"cmd\":\"configure_output\",\"mode\":\"3840x2160@30\",\"scale\":\"2\"}\n");
        assert_eq!(decode::<Command>(&line), Some(cmd));
        assert_eq!(decode::<Command>("{\"cmd\":\"outputs\"}"), Some(Command::Outputs));
        assert_eq!(decode::<Command>("{\"cmd\":\"confirm_output\"}"), Some(Command::ConfirmOutput));
        assert_eq!(decode::<Command>("{\"cmd\":\"revert_output\"}"), Some(Command::RevertOutput));
        assert_eq!(encode(&Command::MoveWindow { id: 7, desk: 3 }), "{\"cmd\":\"move_window\",\"id\":7,\"desk\":3}\n");
        assert_eq!(decode::<Command>("{\"cmd\":\"minimize\",\"id\":7}"), Some(Command::Minimize { id: 7 }));
        // Trả lời không lẫn với trạng thái hay số liệu (công cụ dòng lệnh đọc thử từng loại).
        let reply = encode(&ConfigureReply { configure: ConfigureResult { ok: true, message: "x".into(), confirm_secs: Some(15) } });
        assert_eq!(decode::<OutputsReply>(&reply), None);
        assert_eq!(decode::<State>(&reply), None);
        let outputs = encode(&OutputsReply { outputs: vec![OutputInfo { name: "HDMI-A-1".into(), ..Default::default() }] });
        assert_eq!(decode::<ConfigureReply>(&outputs), None);
        assert_eq!(decode::<OutputsReply>(&outputs).unwrap().outputs[0].name, "HDMI-A-1");
    }

    #[test]
    fn line_buffer_splits_and_keeps_partial() {
        let mut b = LineBuffer::default();
        assert_eq!(b.push(b"{\"a\":1}\n{\"b\""), vec!["{\"a\":1}".to_string()]);
        assert_eq!(b.push(b":2}\n"), vec!["{\"b\":2}".to_string()]);
        assert!(b.push(b"").is_empty());
    }
}
