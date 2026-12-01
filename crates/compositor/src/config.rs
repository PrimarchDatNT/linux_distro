//! Cấu hình của phiên, đọc từ `~/.config/linux-distro/config`. Mỗi dòng `khoá = giá trị`,
//! phần sau dấu `#` là ghi chú. Không có file thì dùng mặc định.
//!
//! ```text
//! scale = 1.5              # tỉ lệ cho mọi màn hình; "auto" (mặc định) = tự đoán theo cỡ màn hình
//! scale.HDMI-A-1 = 1       # riêng một màn hình (tên màn hình có trong session.log)
//! lock-after = 10          # khoá màn hình sau chừng này phút không dùng; 0 = không tự khoá
//! lock-command = swaylock  # dùng chương trình khoá khác thay cho linux-distro-lock
//! terminal = konsole       # terminal mở bằng Super+Enter / Ctrl+Alt+T, có thể kèm tham số
//! gaps = 4                 # khe giữa các ô ở Desktop 2 (px); mặc định tự chọn theo cỡ màn hình
//! ```
//!
//! Module này không phụ thuộc Smithay nên test chạy được trên mọi máy (`cargo test -p compositor`).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;
use std::path::PathBuf;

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
    /// Lệnh khoá màn hình thay cho linux-distro-lock (chạy qua `sh -c`).
    pub lock_command: Option<String>,
    /// Terminal mở bằng Super+Enter / Ctrl+Alt+T; `None` = tự chọn (xem apps.rs).
    pub terminal: Option<String>,
    /// Khe giữa các ô (và lề ngoài) ở Desktop 2, pixel logic; `None` = tự chọn theo màn hình.
    pub gaps: Option<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Self { scale: None, output_scale: HashMap::new(), lock_after_secs: 10 * 60, lock_command: None, terminal: None, gaps: None }
    }
}

/// Thư mục cấu hình của distro: `$XDG_CONFIG_HOME/linux-distro` hoặc `~/.config/linux-distro`.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("linux-distro"))
}

impl Config {
    /// Đọc file cấu hình. Dòng nào sai thì báo ra log và bỏ qua dòng đó.
    pub fn load() -> Self {
        let Some(path) = dir().map(|d| d.join("config")) else { return Self::default() };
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(Config::parse("gaps = auto\n").0.gaps, None);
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
        let (c, warnings) = Config::parse("scale = auto\nscale = 9\nlock-after = -1\nfoo = 1\nvô nghĩa\n");
        assert_eq!(c, Config::default());
        assert_eq!(warnings.len(), 4, "{warnings:?}");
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
