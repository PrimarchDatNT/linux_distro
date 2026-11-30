//! Chọn chương trình cho phiên: terminal mở bằng Super+Enter / Ctrl+Alt+T, và các app tự
//! khởi động theo chuẩn freedesktop (XDG Autostart: `~/.config/autostart`, `/etc/xdg/autostart`).
//!
//! Module này không phụ thuộc Smithay nên test chạy được trên mọi máy (`cargo test -p compositor`).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Tên desktop của phiên trong `XDG_CURRENT_DESKTOP`, dùng cho `OnlyShowIn` / `NotShowIn`.
pub const DESKTOP: &str = "linux-distro";

/// Terminal thử theo thứ tự khi người dùng chưa chọn. konsole là terminal chính của distro (gói phụ
/// thuộc), dùng chung profile, theme, font đã chỉnh trong KDE.
const TERMINALS: [&str; 6] = ["konsole", "ghostty", "foot", "alacritty", "kitty", "weston-terminal"];

/// Tách lệnh terminal thành chương trình và tham số. konsole thì ẩn thanh menu và thanh công cụ trên
/// đầu (cho gọn như một terminal thuần), trừ khi lệnh đã tự chọn hiện/ẩn chúng.
pub fn terminal_command(cand: &str) -> Option<(String, Vec<String>)> {
    let mut parts = cand.split_whitespace().map(String::from);
    let prog = parts.next()?;
    let mut args: Vec<String> = parts.collect();
    if prog.rsplit('/').next() == Some("konsole") {
        for bar in ["menubar", "toolbars"] {
            if !args.iter().any(|a| a == &format!("--show-{bar}") || a == &format!("--hide-{bar}")) {
                args.push(format!("--hide-{bar}"));
            }
        }
    }
    Some((prog, args))
}

/// Lệnh chạy một app từ menu ứng dụng: nếu là konsole thì thêm cờ ẩn thanh menu, thanh công cụ như
/// `terminal_command` (lệnh khác giữ nguyên).
pub fn launch_command(command: &str) -> String {
    let prog = command.split_whitespace().next().unwrap_or("");
    if prog.rsplit('/').next() != Some("konsole") {
        return command.to_string();
    }
    match terminal_command(command) {
        Some((prog, args)) => std::iter::once(prog).chain(args).collect::<Vec<_>>().join(" "),
        None => command.to_string(),
    }
}

/// Terminal mặc định chọn trong KDE (`TerminalApplication` ở mục `[General]` của kdeglobals).
pub fn kde_terminal(kdeglobals: &str) -> Option<String> {
    let mut general = false;
    for line in kdeglobals.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line == "[General]";
        } else if general {
            if let Some(v) = line.strip_prefix("TerminalApplication=") {
                return Some(v.trim().to_string()).filter(|v| !v.is_empty());
            }
        }
    }
    None
}

/// Các lệnh terminal để thử, theo thứ tự: cấu hình `terminal =`, biến `TERMINAL`, terminal mặc định
/// của KDE, rồi danh sách có sẵn. Không trùng nhau.
pub fn terminal_candidates(config: Option<&str>, env: Option<&str>, kde: Option<&str>) -> Vec<String> {
    let mut seen = HashSet::new();
    [config, env, kde]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .chain(TERMINALS.iter().map(|s| s.to_string()))
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

/// Một mục tự khởi động (file .desktop).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Autostart {
    pub exec: String,
    pub try_exec: Option<String>,
    pub hidden: bool,
    pub only_show_in: Option<Vec<String>>,
    pub not_show_in: Vec<String>,
    /// `X-GNOME-Autostart-enabled=false` tắt mục đó (GNOME, nhiều app dùng).
    pub disabled: bool,
}

impl Autostart {
    /// Đọc mục `[Desktop Entry]` của một file .desktop; không phải ứng dụng thì `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut e = Self::default();
        let mut in_entry = false;
        let mut kind = None;
        let list = |v: &str| v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if !in_entry {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "Type" => kind = Some(v.to_string()),
                "Exec" => e.exec = v.to_string(),
                "TryExec" => e.try_exec = Some(v.to_string()),
                "Hidden" => e.hidden = v == "true",
                "OnlyShowIn" => e.only_show_in = Some(list(v)),
                "NotShowIn" => e.not_show_in = list(v),
                "X-GNOME-Autostart-enabled" => e.disabled = v == "false",
                _ => {}
            }
        }
        (kind.as_deref().is_none_or(|k| k == "Application") && !e.exec.is_empty()).then_some(e)
    }

    /// Có chạy mục này trong phiên `desktop` không. `exists`: chương trình có trên máy không.
    pub fn should_run(&self, desktop: &str, exists: impl Fn(&str) -> bool) -> bool {
        if self.hidden || self.disabled {
            return false;
        }
        if self.only_show_in.as_ref().is_some_and(|l| !l.iter().any(|d| d == desktop)) {
            return false;
        }
        if self.not_show_in.iter().any(|d| d == desktop) {
            return false;
        }
        self.try_exec.as_deref().is_none_or(&exists)
    }

    /// Lệnh để chạy qua `sh -c`: bỏ các mã `%f %u %i %c %k…` (không có file nào để mở lúc khởi
    /// động), `%%` thành `%`.
    pub fn command(&self) -> String {
        let mut out = String::new();
        let mut chars = self.exec.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%' {
                match chars.next() {
                    Some('%') => out.push('%'),
                    _ => {}
                }
            } else {
                out.push(c);
            }
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Tên chương trình được chạy (bỏ đường dẫn), ví dụ `fcitx5` cho `Exec=/usr/bin/fcitx5`.
    pub fn program(&self) -> &str {
        let first = self.exec.split_whitespace().next().unwrap_or("");
        first.rsplit('/').next().unwrap_or(first)
    }
}

/// Các thư mục tự khởi động, ưu tiên trước: `$XDG_CONFIG_HOME/autostart` (hoặc
/// `~/.config/autostart`), rồi từng thư mục trong `$XDG_CONFIG_DIRS` (mặc định `/etc/xdg`).
pub fn autostart_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let dirs = std::env::var("XDG_CONFIG_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    home.into_iter().chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from)).map(|d| d.join("autostart")).collect()
}

/// Đọc mọi mục tự khởi động trong `dirs`. File cùng tên ở thư mục đứng trước che file ở thư mục
/// sau (người dùng tắt một mục hệ thống bằng file cùng tên có `Hidden=true`). Trả về (tên file, mục).
pub fn collect(dirs: &[PathBuf]) -> Vec<(String, Autostart)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(read) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")).collect();
        files.sort();
        for path in files {
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(String::from) else { continue };
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(e) = std::fs::read_to_string(&path).ok().as_deref().and_then(Autostart::parse) {
                out.push((name, e));
            }
        }
    }
    out
}

/// Có chương trình `name` (đường dẫn tuyệt đối, hoặc tên tìm trong PATH).
pub fn program_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_order_prefers_user_choice_then_kde_default() {
        let c = terminal_candidates(Some("kitty"), None, Some("foot"));
        assert_eq!(&c[..3], ["kitty", "foot", "konsole"]);
        assert_eq!(c.iter().filter(|t| *t == "foot").count(), 1, "không trùng");
        let c = terminal_candidates(None, None, None);
        assert_eq!(&c[..4], ["konsole", "ghostty", "foot", "alacritty"], "konsole là terminal chính");
        assert_eq!(terminal_candidates(Some("  "), Some("foot"), None)[0], "foot");
        let kde = "[General]\nfixed=Hack\nTerminalApplication=konsole --profile datnt\n[KDE]\nTerminalApplication=sai";
        assert_eq!(kde_terminal(kde).as_deref(), Some("konsole --profile datnt"));
        assert_eq!(kde_terminal("[KDE]\nTerminalApplication=x\n"), None);
    }

    #[test]
    fn konsole_hides_its_menubar_and_toolbars() {
        let (p, a) = terminal_command("konsole").unwrap();
        assert_eq!((p.as_str(), a), ("konsole", vec!["--hide-menubar".to_string(), "--hide-toolbars".to_string()]));
        let (_, a) = terminal_command("/usr/bin/konsole --profile datnt --show-toolbars").unwrap();
        assert_eq!(a, ["--profile", "datnt", "--show-toolbars", "--hide-menubar"], "tự chọn hiện thanh công cụ thì giữ");
        let (p, a) = terminal_command("foot -e htop").unwrap();
        assert_eq!((p.as_str(), a), ("foot", vec!["-e".to_string(), "htop".to_string()]));
        assert!(terminal_command("   ").is_none());
        // Konsole mở từ menu ứng dụng (Exec=konsole) cũng được ẩn thanh; app khác giữ nguyên.
        assert_eq!(launch_command("konsole"), "konsole --hide-menubar --hide-toolbars");
        assert_eq!(launch_command("/usr/bin/konsole --workdir /tmp"), "/usr/bin/konsole --workdir /tmp --hide-menubar --hide-toolbars");
        assert_eq!(launch_command("dolphin --new-window"), "dolphin --new-window");
    }

    #[test]
    fn autostart_entries_follow_the_spec() {
        let parse = |s: &str| Autostart::parse(s).unwrap();
        let has = |p: &str| p != "khong-co";
        // arch-update-tray của CachyOS: không giới hạn desktop, chạy.
        let e = parse("[Desktop Entry]\nType=Application\nExec=/bin/sh -c \"sleep 3 && arch-update --tray\"\n");
        assert!(e.should_run(DESKTOP, has));
        assert_eq!(e.command(), "/bin/sh -c \"sleep 3 && arch-update --tray\"");
        // Dành riêng KDE: không chạy trong phiên này.
        assert!(!parse("[Desktop Entry]\nExec=kaccess\nOnlyShowIn=KDE\n").should_run(DESKTOP, has));
        assert!(parse("[Desktop Entry]\nExec=x\nOnlyShowIn=KDE;linux-distro;\n").should_run(DESKTOP, has));
        assert!(!parse("[Desktop Entry]\nExec=x\nNotShowIn=linux-distro\n").should_run(DESKTOP, has));
        assert!(!parse("[Desktop Entry]\nExec=x\nHidden=true\n").should_run(DESKTOP, has));
        assert!(!parse("[Desktop Entry]\nExec=x\nX-GNOME-Autostart-enabled=false\n").should_run(DESKTOP, has));
        assert!(!parse("[Desktop Entry]\nExec=x\nTryExec=khong-co\n").should_run(DESKTOP, has));
        // Mã %u %F bị bỏ, %% thành %.
        assert_eq!(parse("[Desktop Entry]\nExec=app --open %U --pct 50%%\n").command(), "app --open --pct 50%");
        assert_eq!(parse("[Desktop Entry]\nExec=/usr/bin/fcitx5\n").program(), "fcitx5");
        // Không phải ứng dụng, hoặc không có Exec: bỏ.
        assert!(Autostart::parse("[Desktop Entry]\nType=Link\nExec=x\n").is_none());
        assert!(Autostart::parse("[Desktop Entry]\nName=y\n").is_none());
        // Khoá ở mục khác không tính.
        assert_eq!(parse("[Desktop Entry]\nExec=a\n[Desktop Action b]\nExec=b\n").exec, "a");
    }

    #[test]
    fn user_autostart_overrides_system_file_with_same_name() {
        let base = std::env::temp_dir().join(format!("autostart-test-{}", std::process::id()));
        let (user, system) = (base.join("user"), base.join("system"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(system.join("a.desktop"), "[Desktop Entry]\nExec=a\n").unwrap();
        std::fs::write(system.join("b.desktop"), "[Desktop Entry]\nExec=b\n").unwrap();
        std::fs::write(user.join("a.desktop"), "[Desktop Entry]\nExec=a\nHidden=true\n").unwrap();
        std::fs::write(system.join("ghi-chu.txt"), "khong phai desktop").unwrap();
        let all = collect(&[user, system]);
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a.desktop", "b.desktop"]);
        assert!(all[0].1.hidden, "bản của người dùng che bản hệ thống");
        let _ = std::fs::remove_dir_all(&base);
    }
}
