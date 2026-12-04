//! Cấu hình của phiên, đọc từ `~/.config/tre/config`. Mỗi dòng `khoá = giá trị`,
//! phần sau dấu `#` là ghi chú. Không có file thì dùng mặc định.
//!
//! ```text
//! scale = 1.5              # tỉ lệ cho mọi màn hình; "auto" (mặc định) = tự đoán theo cỡ màn hình
//! scale.HDMI-A-1 = 1       # riêng một màn hình (tên màn hình có trong session.log)
//! lock-after = 10          # khoá màn hình sau chừng này phút không dùng; 0 = không tự khoá
//! lock-command = swaylock  # dùng chương trình khoá khác thay cho tre-lock
//! terminal = konsole       # terminal mở bằng Super+Enter / Ctrl+Alt+T, có thể kèm tham số
//! gaps = 4                 # khe giữa các ô ở Desktop 2 (px); mặc định tự chọn theo cỡ màn hình
//! mode = auto              # chế độ màn hình; "auto" (mặc định) = độ phân giải ưu tiên, tần số cao nhất
//! mode.HDMI-A-1 = 2560x1440@75   # riêng một màn hình; "preferred" = đúng chế độ màn hình đề nghị
//! night-light = 19:00-06:00      # lịch Night Light: "always", "sun" (mặt trời lặn tới mọc) hoặc giờ
//! accent = 3daee9          # màu nhấn của theme (mã màu, không viết dấu #); đổi được trong trung tâm điều khiển
//! ```
//!
//! Module này không phụ thuộc Smithay nên test chạy được trên mọi máy (`cargo test -p compositor`).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;

/// Tỉ lệ nhỏ nhất và lớn nhất cho phép.
pub const MIN_SCALE: f64 = 0.5;
pub const MAX_SCALE: f64 = 4.0;
/// Mỗi lần bấm phím phóng to/thu nhỏ đổi tỉ lệ chừng này.
pub const SCALE_STEP: f64 = 0.25;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Tỉ lệ cho mọi màn hình; `None` = tự đoán.
    pub scale: Option<f64>,
    /// Tỉ lệ riêng theo tên màn hình, ưu tiên hơn `scale`.
    pub output_scale: HashMap<String, f64>,
    /// Khoá màn hình sau chừng này giây không dùng; 0 = không tự khoá.
    pub lock_after_secs: u64,
    /// Lệnh khoá màn hình thay cho tre-lock (chạy qua `sh -c`).
    pub lock_command: Option<String>,
    /// Terminal mở bằng Super+Enter / Ctrl+Alt+T; `None` = tự chọn (xem `domain::apps`).
    pub terminal: Option<String>,
    /// Khe giữa các ô (và lề ngoài) ở Desktop 2, pixel logic; `None` = tự chọn theo màn hình.
    pub gaps: Option<u32>,
    /// Chế độ hiển thị cho mọi màn hình.
    pub mode: ModeChoice,
    /// Chế độ riêng theo tên màn hình, ưu tiên hơn `mode`.
    pub output_mode: HashMap<String, ModeChoice>,
    /// Lịch Night Light (`always`, `sun`, `19:00-06:00`); `None` = theo thiết lập của KDE.
    pub night_light: Option<String>,
    /// Màu nhấn của theme; `None` = mặc định (xanh lá).
    pub accent: Option<[u8; 3]>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: None,
            output_scale: HashMap::new(),
            lock_after_secs: 10 * 60,
            lock_command: None,
            terminal: None,
            gaps: None,
            mode: ModeChoice::Auto,
            output_mode: HashMap::new(),
            night_light: None,
            accent: None,
        }
    }
}

/// Chế độ hiển thị (độ phân giải, tần số quét) muốn dùng cho một màn hình.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModeChoice {
    /// Độ phân giải màn hình đề nghị, ở tần số quét cao nhất màn hình có (mặc định). Nhiều màn
    /// hình 75/100/144 Hz vẫn đề nghị 60 Hz; KDE, GNOME cũng phải chọn tay mới lên tần số cao.
    Auto,
    /// Đúng chế độ màn hình đề nghị (cờ PREFERRED trong EDID), thường là 60 Hz.
    Preferred,
    /// Độ phân giải cho trước; tần số gần nhất với số Hz cho trước, không ghi thì cao nhất.
    Exact { width: u16, height: u16, refresh_hz: Option<f64> },
}

impl ModeChoice {
    /// Đọc `auto`, `preferred`, `2560x1440` hoặc `2560x1440@100`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => return Some(Self::Auto),
            "preferred" => return Some(Self::Preferred),
            _ => {}
        }
        let (size, refresh) = match value.split_once('@') {
            Some((size, hz)) => (size, Some(hz.trim().parse::<f64>().ok().filter(|hz| *hz > 0.0)?)),
            None => (value, None),
        };
        let (w, h) = size.trim().split_once(['x', 'X', '×'])?;
        let (width, height) = (w.trim().parse::<u16>().ok()?, h.trim().parse::<u16>().ok()?);
        (width > 0 && height > 0).then_some(Self::Exact { width, height, refresh_hz: refresh })
    }
}

/// Những gì cần biết về một chế độ màn hình báo để chọn (không phụ thuộc DRM, để test được).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModeInfo {
    pub width: u16,
    pub height: u16,
    /// Tần số quét, mHz (như `smithay::output::Mode::refresh`).
    pub refresh: i32,
    /// Màn hình đề nghị chế độ này.
    pub preferred: bool,
    /// Quét xen kẽ (TV cũ): không tự chọn, chỉ dùng khi không còn cách nào khác.
    pub interlaced: bool,
}

/// Chọn chế độ trong danh sách màn hình báo; trả về vị trí trong `modes`. `None` khi danh sách
/// rỗng, hoặc `Exact` mà màn hình không có độ phân giải đó (người gọi quay về `Auto`).
pub fn pick_mode(modes: &[ModeInfo], choice: ModeChoice) -> Option<usize> {
    let preferred = modes.iter().position(|m| m.preferred).or((!modes.is_empty()).then_some(0))?;
    let (width, height, target) = match choice {
        ModeChoice::Preferred => return Some(preferred),
        ModeChoice::Auto => (modes[preferred].width, modes[preferred].height, None),
        ModeChoice::Exact { width, height, refresh_hz } => (width, height, refresh_hz.map(|hz| (hz * 1000.0).round() as i64)),
    };
    let same_size = |m: &&ModeInfo| m.width == width && m.height == height;
    // Bỏ chế độ xen kẽ nếu cùng độ phân giải còn chế độ quét liền.
    let progressive = modes.iter().filter(same_size).any(|m| !m.interlaced);
    let candidates = modes.iter().enumerate().filter(|(_, m)| same_size(m) && (!progressive || !m.interlaced));
    match target {
        // Gần tần số muốn nhất; bằng nhau thì lấy chế độ đề nghị, rồi chế độ đứng trước.
        Some(t) => candidates.min_by_key(|(i, m)| ((m.refresh as i64 - t).abs(), !m.preferred, *i)).map(|(i, _)| i),
        // Tần số cao nhất; bằng nhau thì lấy chế độ đề nghị, rồi chế độ đứng trước.
        None => candidates.max_by_key(|(i, m)| (m.refresh, m.preferred, std::cmp::Reverse(*i))).map(|(i, _)| i),
    }
}

impl Config {
    /// Đọc file cấu hình. Dòng nào sai thì báo ra log và bỏ qua dòng đó.
    pub fn load() -> Self {
        let Some(path) = platform::xdg::app_config_dir().map(|d| d.join("config")) else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        let (config, warnings) = Self::parse(&text);
        for w in warnings {
            eprintln!("{}: {w}", path.display());
        }
        config
    }

    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut c = Self::default();
        let mut warnings = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warnings.push(format!("dòng {}: thiếu dấu '=': {raw}", n + 1));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let scale = || match value {
                "auto" => Ok(None),
                v => v
                    .parse::<f64>()
                    .ok()
                    .filter(|s| (MIN_SCALE..=MAX_SCALE).contains(s))
                    .map(|s| Some(normalize_scale(s)))
                    .ok_or_else(|| format!("dòng {}: tỉ lệ phải là 'auto' hoặc một số từ {MIN_SCALE} tới {MAX_SCALE}", n + 1)),
            };
            let mode = || {
                ModeChoice::parse(value).ok_or_else(|| {
                    format!("dòng {}: chế độ phải là 'auto', 'preferred' hoặc dạng 2560x1440 / 2560x1440@100", n + 1)
                })
            };
            let result = match key {
                "scale" => scale().map(|s| c.scale = s),
                _ if key.starts_with("scale.") => scale().map(|s| {
                    let name = key["scale.".len()..].to_string();
                    match s {
                        Some(s) => c.output_scale.insert(name, s),
                        None => c.output_scale.remove(&name),
                    };
                }),
                "lock-after" => value
                    .parse::<f64>()
                    .ok()
                    .filter(|m| *m >= 0.0)
                    .map(|m| c.lock_after_secs = (m * 60.0).round() as u64)
                    .ok_or_else(|| format!("dòng {}: lock-after phải là số phút (0 = không tự khoá)", n + 1)),
                "lock-command" => {
                    c.lock_command = Some(value.to_string()).filter(|v| !v.is_empty());
                    Ok(())
                }
                "terminal" => {
                    c.terminal = Some(value.to_string()).filter(|v| !v.is_empty());
                    Ok(())
                }
                "gaps" => match value {
                    "auto" => {
                        c.gaps = None;
                        Ok(())
                    }
                    v => v
                        .parse::<u32>()
                        .ok()
                        .filter(|g| *g <= MAX_GAP)
                        .map(|g| c.gaps = Some(g))
                        .ok_or_else(|| format!("dòng {}: gaps phải là 'auto' hoặc số pixel từ 0 tới {MAX_GAP}", n + 1)),
                },
                "mode" => mode().map(|m| c.mode = m),
                "night-light" => {
                    // "sun" cần toạ độ của KDE, chỉ biết lúc chạy: kiểm tra dạng với một toạ độ tạm.
                    crate::domain::night_light::Schedule::parse(value, Some((0.0, 0.0)))
                        .map(|_| c.night_light = Some(value.to_string()))
                        .ok_or_else(|| format!("dòng {}: night-light phải là 'always', 'sun' hoặc dạng 19:00-06:00", n + 1))
                }
                // Thanh bar đọc dòng này (số mục lịch sử clipboard); ở đây chỉ kiểm tra cho đúng dạng.
                "clipboard-history" => value
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=2048).contains(n))
                    .map(|_| ())
                    .ok_or_else(|| format!("dòng {}: clipboard-history phải là số mục từ 1 tới 2048", n + 1)),
                _ if key.starts_with("mode.") => mode().map(|m| {
                    c.output_mode.insert(key["mode.".len()..].to_string(), m);
                }),
                "accent" => ui_kit::palette::parse_hex(value)
                    .map(|rgb| c.accent = Some(rgb))
                    .ok_or_else(|| format!("dòng {}: accent phải là mã màu dạng 3daee9 (không viết dấu #)", n + 1)),
                _ => Err(format!("dòng {}: không hiểu khoá '{key}'", n + 1)),
            };
            if let Err(w) = result {
                warnings.push(w);
            }
        }
        (c, warnings)
    }

    /// Tỉ lệ người dùng đặt cho màn hình `output`, nếu có.
    pub fn scale_for(&self, output: &str) -> Option<f64> {
        self.output_scale.get(output).copied().or(self.scale)
    }

    /// Chế độ hiển thị muốn dùng cho màn hình `output`.
    /// Chế độ người dùng tự đặt cho màn hình `output` (riêng nó, hay chung mọi màn hình); `None` nếu
    /// để tự chọn (`auto`, mặc định).
    pub fn configured_mode(&self, output: &str) -> Option<ModeChoice> {
        Some(self.mode_for(output)).filter(|m| *m != ModeChoice::Auto)
    }

    pub fn mode_for(&self, output: &str) -> ModeChoice {
        self.output_mode.get(output).copied().unwrap_or(self.mode)
    }
}

/// Khe lớn nhất cho phép đặt trong cấu hình.
pub const MAX_GAP: u32 = 32;

/// Khe giữa các ô (và lề ngoài) ở Desktop 2 cho màn hình rộng `width` pixel logic: màn nhỏ cỡ
/// laptop thì hẹp cho đỡ phí chỗ (1366 → 4 px), Full HD 6 px, màn lớn hơn 8 px. Cấu hình
/// `gaps = N` thì dùng N.
pub fn gap_for(width: i32, configured: Option<u32>) -> i32 {
    if let Some(g) = configured {
        return g.min(MAX_GAP) as i32;
    }
    match width {
        ..=1440 => 4,
        ..=1920 => 6,
        _ => 8,
    }
}

/// Đưa tỉ lệ về khoảng cho phép và làm tròn về bội của 1/120 (đơn vị của giao thức
/// fractional-scale), để app và compositor tính ra đúng cùng một số pixel.
pub fn normalize_scale(scale: f64) -> f64 {
    (scale.clamp(MIN_SCALE, MAX_SCALE) * 120.0).round() / 120.0
}

/// Tỉ lệ kế tiếp khi phóng to (`up`) hoặc thu nhỏ, theo bậc [`SCALE_STEP`].
pub fn step_scale(current: f64, up: bool) -> f64 {
    let steps = (current / SCALE_STEP).round();
    let next = if up { steps + 1.0 } else { steps - 1.0 };
    normalize_scale(next * SCALE_STEP)
}

/// Đoán tỉ lệ hợp lý từ cỡ màn hình (mm, theo EDID) và độ phân giải (pixel): tính mật độ điểm
/// ảnh rồi chia cho mật độ "dễ đọc" (màn laptop nhìn gần nên cao hơn màn để bàn), làm tròn tới bậc
/// 0,25. Cách làm giống GNOME (mutter), nhưng cho phép tỉ lệ lẻ.
pub fn guess_scale(size_mm: (i32, i32), mode: (i32, i32)) -> f64 {
    let (w_mm, h_mm) = (size_mm.0 as f64, size_mm.1 as f64);
    let (w, h) = (mode.0 as f64, mode.1 as f64);
    // Máy chiếu, TV hay báo cỡ 0 hoặc chỉ báo tỉ lệ khung hình (ví dụ 16×9 cm): không đoán.
    // Màn thật nhỏ nhất thường gặp (laptop 10") cũng rộng hơn 200 mm.
    if w_mm < 200.0 || h_mm < 100.0 || w <= 0.0 || h <= 0.0 {
        return 1.0;
    }
    let diag_in = w_mm.hypot(h_mm) / 25.4;
    let dpi = w.hypot(h) / diag_in;
    let target = if diag_in < 20.0 { 135.0 } else { 120.0 };
    let mut scale = ((dpi / target) / SCALE_STEP).round() * SCALE_STEP;
    scale = scale.clamp(1.0, 3.0);
    // Không để màn hình logic nhỏ hơn 800×480.
    while scale > 1.0 && (w / scale) * (h / scale) < 800.0 * 480.0 {
        scale -= SCALE_STEP;
    }
    scale
}

/// Nội dung cấu hình `text` sau khi đặt `key = value`: thay mọi dòng đang có của khoá đó (giữ ghi chú
/// sau dấu `#` trên dòng; có nhiều dòng thì dòng sau thắng, nên phải thay cả), không có thì thêm vào
/// cuối. Các dòng khác giữ nguyên.
pub fn with_value(text: &str, key: &str, value: &str) -> String {
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|line| {
            let (body, comment) = line.split_once('#').map_or((line, None), |(b, c)| (b, Some(c)));
            if !body.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
                return line.to_string();
            }
            found = true;
            match comment {
                Some(c) => format!("{key} = {value}   #{c}"),
                None => format!("{key} = {value}"),
            }
        })
        .collect();
    if !found {
        out.push(format!("{key} = {value}"));
    }
    out.join("\n") + "\n"
}

/// Đặt `key = value` trong `~/.config/tre/config` (tạo file nếu chưa có), xem [`save_value_at`].
pub fn save_value(key: &str, value: &str) -> std::io::Result<()> {
    let dir = platform::xdg::app_config_dir().ok_or_else(|| std::io::Error::other("không biết thư mục cấu hình"))?;
    std::fs::create_dir_all(&dir)?;
    save_value_at(&dir.join("config"), key, value)
}

/// Đặt `key = value` trong file cấu hình `path`: ghi qua file tạm rồi đổi tên (không bao giờ để lại
/// file ghi dở). File là liên kết (dotfiles) thì ghi vào file thật, giữ liên kết; giữ quyền của file.
/// Đọc không được (không có quyền, không phải UTF-8) thì báo lỗi, không ghi đè mất cấu hình.
pub fn save_value_at(path: &std::path::Path, key: &str, value: &str) -> std::io::Result<()> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let tmp = path.with_file_name(format!(".config.tmp-{}", std::process::id()));
    let written = std::fs::write(&tmp, with_value(&text, key, value)).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(&path) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_is_read_and_written_in_place() {
        let (c, w) = Config::parse("accent = 3daee9\n");
        assert_eq!((c.accent, w.len()), (Some([0x3d, 0xae, 0xe9]), 0));
        let (c, w) = Config::parse("accent = #3daee9\n");
        assert_eq!(c.accent, None, "dấu # mở đầu ghi chú: giá trị rỗng");
        assert_eq!(w.len(), 1);
        let text = "# Cấu hình\nscale = 1.5\naccent = 41c77c   # xanh lá\nterminal = konsole\n";
        assert_eq!(
            with_value(text, "accent", "3daee9"),
            "# Cấu hình\nscale = 1.5\naccent = 3daee9   # xanh lá\nterminal = konsole\n"
        );
        assert_eq!(with_value("scale = 2\n", "accent", "e85ca8"), "scale = 2\naccent = e85ca8\n");
        assert_eq!(with_value("", "accent", "e85ca8"), "accent = e85ca8\n");
        assert_eq!(with_value("# accent = 000000\n", "accent", "e85ca8"), "# accent = 000000\naccent = e85ca8\n", "dòng ghi chú không tính");
        assert_eq!(
            with_value("accent = 111111\nscale = 2\naccent = 222222\n", "accent", "e85ca8"),
            "accent = e85ca8\nscale = 2\naccent = e85ca8\n",
            "dòng sau không còn đè giá trị mới"
        );
    }

    #[test]
    fn saving_keeps_links_and_never_clobbers() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = std::env::temp_dir().join(format!("tre-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let real = dir.join("dotfiles/config");
        std::fs::write(&real, "terminal = foot\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("config");
        symlink(&real, &link).unwrap();
        save_value_at(&link, "accent", "3daee9").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "liên kết còn nguyên");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "terminal = foot\naccent = 3daee9\n");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        // File không phải UTF-8: báo lỗi, giữ nguyên nội dung.
        std::fs::write(&real, b"terminal = foot\n\xff\n").unwrap();
        assert!(save_value_at(&link, "accent", "e85ca8").is_err());
        assert_eq!(std::fs::read(&real).unwrap(), b"terminal = foot\n\xff\n");
        // Chưa có file: tạo mới; không để lại file tạm.
        let fresh = dir.join("new-config");
        save_value_at(&fresh, "accent", "e85ca8").unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "accent = e85ca8\n");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("tmp")).collect();
        assert!(left.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parse_full_file() {
        let (c, warnings) = Config::parse(
            "# cấu hình\n\
             scale = 1.5\n\
             scale.HDMI-A-1 = 1   # màn phụ\n\
             lock-after = 5\n\
             lock-command = swaylock -f\n\
             terminal = konsole --profile datnt\n\
             gaps = 2\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c.scale, Some(1.5));
        assert_eq!(c.scale_for("HDMI-A-1"), Some(1.0));
        assert_eq!(c.scale_for("eDP-1"), Some(1.5));
        assert_eq!(c.lock_after_secs, 300);
        assert_eq!(c.lock_command.as_deref(), Some("swaylock -f"));
        assert_eq!(c.terminal.as_deref(), Some("konsole --profile datnt"));
        assert_eq!(c.gaps, Some(2));
        assert!(!Config::parse("gaps = 99\n").1.is_empty(), "quá lớn thì báo");
        assert_eq!(Config::parse("gaps = auto\n").0.gaps, None);        assert_eq!(c.night_light, None);
        assert_eq!(Config::parse("night-light = 19:00-06:00\n").0.night_light.as_deref(), Some("19:00-06:00"));
        assert_eq!(Config::parse("night-light = sun\n").0.night_light.as_deref(), Some("sun"));
        assert_eq!(Config::parse("night-light = tối\n").1.len(), 1, "sai dạng thì báo");
    }

    #[test]
    fn parse_modes() {
        let (c, warnings) = Config::parse("mode = preferred\nmode.HDMI-A-1 = 2560x1440@100\nmode.DP-1 = 1920x1080\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c.mode_for("eDP-1"), ModeChoice::Preferred);
        assert_eq!(c.mode_for("HDMI-A-1"), ModeChoice::Exact { width: 2560, height: 1440, refresh_hz: Some(100.0) });
        assert_eq!(c.mode_for("DP-1"), ModeChoice::Exact { width: 1920, height: 1080, refresh_hz: None });
        assert_eq!(Config::default().mode_for("HDMI-A-1"), ModeChoice::Auto);
        assert_eq!(ModeChoice::parse("2560×1440 @ 59.95"), Some(ModeChoice::Exact { width: 2560, height: 1440, refresh_hz: Some(59.95) }));
        for bad in ["mode = 2560", "mode = 0x1440", "mode = 2560x1440@", "mode = 2560x1440@-5", "mode = max"] {
            assert_eq!(Config::parse(bad).1.len(), 1, "{bad}");
        }
    }

    fn m(width: u16, height: u16, refresh: i32, preferred: bool) -> ModeInfo {
        ModeInfo { width, height, refresh, preferred, interlaced: false }
    }

    #[test]
    fn picks_highest_refresh_at_preferred_size() {
        // ViewSonic VA2708-QHD: đề nghị 2560×1440 @ 59,95 Hz, có cả 100 Hz và 75 Hz.
        let modes = [
            m(2560, 1440, 59_951, true),
            m(2560, 1440, 100_000, false),
            m(2560, 1440, 74_968, false),
            m(1920, 1080, 120_000, false),
            m(1920, 1080, 60_000, false),
        ];
        assert_eq!(pick_mode(&modes, ModeChoice::Auto), Some(1), "100 Hz, không nhảy sang 1080p 120 Hz");
        assert_eq!(pick_mode(&modes, ModeChoice::Preferred), Some(0));
        let exact = |w, h, hz| ModeChoice::Exact { width: w, height: h, refresh_hz: hz };
        assert_eq!(pick_mode(&modes, exact(2560, 1440, Some(75.0))), Some(2));
        assert_eq!(pick_mode(&modes, exact(2560, 1440, Some(60.0))), Some(0));
        assert_eq!(pick_mode(&modes, exact(2560, 1440, Some(144.0))), Some(1), "không có thì lấy gần nhất");
        assert_eq!(pick_mode(&modes, exact(1920, 1080, None)), Some(3));
        assert_eq!(pick_mode(&modes, exact(3840, 2160, None)), None, "không có độ phân giải đó");
        assert_eq!(pick_mode(&[], ModeChoice::Auto), None);
    }

    #[test]
    fn pick_mode_edge_cases() {
        // Không chế độ nào có cờ đề nghị: lấy độ phân giải của chế độ đầu tiên.
        assert_eq!(pick_mode(&[m(1366, 768, 60_000, false), m(1366, 768, 40_000, false)], ModeChoice::Auto), Some(0));
        // Cùng tần số: giữ chế độ đề nghị.
        assert_eq!(pick_mode(&[m(1920, 1080, 60_000, false), m(1920, 1080, 60_000, true)], ModeChoice::Auto), Some(1));
        // Chế độ xen kẽ không được chọn dù "tần số" cao hơn.
        let interlaced = ModeInfo { interlaced: true, ..m(1920, 1080, 120_000, false) };
        assert_eq!(pick_mode(&[m(1920, 1080, 60_000, true), interlaced], ModeChoice::Auto), Some(0));
        assert_eq!(pick_mode(&[interlaced], ModeChoice::Auto), Some(0), "chỉ có chế độ xen kẽ thì vẫn dùng");
    }

    #[test]
    fn gaps_follow_screen_size() {
        assert_eq!(gap_for(1366, None), 4, "laptop nhỏ");
        assert_eq!(gap_for(1280, None), 4);
        assert_eq!(gap_for(1920, None), 6, "Full HD");
        assert_eq!(gap_for(2560, None), 8);
        assert_eq!(gap_for(2560, Some(0)), 0, "cấu hình thắng");
        assert_eq!(gap_for(1366, Some(99)), MAX_GAP as i32);
    }

    #[test]
    fn defaults_and_bad_lines() {
        let (c, warnings) = Config::parse("scale = auto\nscale = 9\nlock-after = -1\nfoo = 1\nvô nghĩa\nclipboard-history = 0\n");
        assert_eq!(c, Config::default());
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(Config::parse("clipboard-history = 100").1.is_empty(), "khoá của thanh bar");
        assert_eq!(Config::default().lock_after_secs, 600);
        assert_eq!(Config::parse("lock-after = 0").0.lock_after_secs, 0);
    }

    #[test]
    fn scale_rounding_and_steps() {
        assert_eq!(normalize_scale(1.333), 160.0 / 120.0);
        assert_eq!(normalize_scale(10.0), MAX_SCALE);
        assert_eq!(step_scale(1.0, true), 1.25);
        assert_eq!(step_scale(1.25, false), 1.0);
        assert_eq!(step_scale(1.3, true), 1.5);
        assert_eq!(step_scale(MIN_SCALE, false), MIN_SCALE);
    }

    #[test]
    fn guesses_for_common_screens() {
        // Laptop 14" 2880×1800 (kiểu MacBook/ThinkPad X1).
        assert_eq!(guess_scale((302, 189), (2880, 1800)), 1.75);
        // Laptop 13,3" Full HD.
        assert_eq!(guess_scale((294, 165), (1920, 1080)), 1.25);
        // Laptop 15,6" Full HD.
        assert_eq!(guess_scale((344, 194), (1920, 1080)), 1.0);
        // Laptop 16" 2560×1600.
        assert_eq!(guess_scale((345, 215), (2560, 1600)), 1.5);
        // Màn để bàn 27" 2560×1440 và 24" Full HD: giữ 1.
        assert_eq!(guess_scale((597, 336), (2560, 1440)), 1.0);
        assert_eq!(guess_scale((531, 299), (1920, 1080)), 1.0);
        // Màn để bàn 27" 4K và 24" 4K.
        assert_eq!(guess_scale((597, 336), (3840, 2160)), 1.25);
        assert_eq!(guess_scale((527, 296), (3840, 2160)), 1.5);
        // Cỡ không rõ (máy chiếu báo 0 hoặc 16×9 cm).
        assert_eq!(guess_scale((0, 0), (3840, 2160)), 1.0);
        assert_eq!(guess_scale((160, 90), (1920, 1080)), 1.0);
    }
}
