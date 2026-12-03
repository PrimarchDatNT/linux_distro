//! Các phiên đăng nhập được: file `.desktop` trong `wayland-sessions` của các thư mục dữ liệu XDG
//! (`/usr/share/wayland-sessions/tre.desktop`, `plasma.desktop`…). Phiên X11 (`xsessions`) cần chạy X
//! server trước nên không liệt kê.

use std::path::PathBuf;

/// Một phiên.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// Tên file bỏ đuôi `.desktop` (`tre`, `plasma`): để nhớ lần chọn trước.
    pub id: String,
    /// Tên hiện ra (`TRE`, `Plasma (Wayland)`).
    pub name: String,
    /// Lệnh của `Exec=`, đã tách thành từng tham số.
    pub cmd: Vec<String>,
    /// `DesktopNames=` (`KDE`, `TRE`).
    pub desktop_names: Vec<String>,
}

impl Session {
    /// Biến môi trường gửi kèm khi mở phiên (greetd đưa vào PAM, logind ghi nhận loại phiên Wayland).
    pub fn env(&self) -> Vec<String> {
        let desktop = if self.desktop_names.is_empty() { vec![self.id.clone()] } else { self.desktop_names.clone() };
        vec![
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_SESSION_DESKTOP={}", desktop[0]),
            format!("XDG_CURRENT_DESKTOP={}", desktop.join(":")),
            format!("DESKTOP_SESSION={}", self.id),
        ]
    }
}

/// Đọc một file phiên. `None` nếu file ẩn (`Hidden`, `NoDisplay`), thiếu `Exec` hay chương trình của
/// `TryExec` không có (`exists`).
pub fn parse(id: &str, text: &str, exists: impl Fn(&str) -> bool) -> Option<Session> {
    let mut in_entry = false;
    let (mut name, mut exec, mut try_exec, mut names) = (None, None, None, Vec::new());
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "TryExec" => try_exec = Some(value.to_string()),
            "DesktopNames" => names = platform::desktop_entry::split_list(value),
            "Hidden" | "NoDisplay" if value == "true" => return None,
            _ => {}
        }
    }
    if try_exec.is_some_and(|p| !exists(&p)) {
        return None;
    }
    let cmd = split_exec(&exec?)?;
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string());
    Some(Session { id: id.to_string(), name, cmd, desktop_names: names })
}

/// Tách `Exec=` thành từng tham số theo luật của Desktop Entry: cách nhau bằng khoảng trắng, trong
/// ngoặc kép thì `\"`, `` \` ``, `\$`, `\\` là ký tự thường; bỏ các mã `%f`, `%U`…, `%%` thành `%`.
/// `None` nếu ngoặc kép không đóng hay không còn tham số nào.
pub fn split_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                has = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            e @ ('"' | '`' | '$' | '\\') => cur.push(e),
                            other => {
                                cur.push('\\');
                                cur.push(other);
                            }
                        },
                        other => cur.push(other),
                    }
                }
            }
            c if c.is_whitespace() => {
                if has {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            // `%%` là dấu %; mã như %f, %U thì bỏ đi (mở phiên không kèm file).
            '%' => {
                if chars.next() == Some('%') {
                    cur.push('%');
                    has = true;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        args.push(cur);
    }
    (!args.is_empty()).then_some(args)
}

/// Mọi phiên trong `wayland-sessions` của `data_dirs` (thư mục đứng trước được ưu tiên khi trùng tên
/// file). TRE đứng đầu, còn lại theo tên.
pub fn load_from(data_dirs: &[PathBuf], exists: impl Fn(&str) -> bool) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in data_dirs {
        let Ok(entries) = std::fs::read_dir(dir.join("wayland-sessions")) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".desktop")) else { continue };
            if !seen.insert(id.to_string()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if let Some(s) = parse(id, &text, &exists) {
                out.push(s);
            }
        }
    }
    out.sort_by_key(|s| (s.id != "tre", s.name.to_lowercase()));
    out
}

/// Các phiên của máy này.
pub fn load() -> Vec<Session> {
    load_from(&platform::xdg::data_dirs(), platform::path::program_exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_are_split_like_the_spec() {
        let s = |e: &str| split_exec(e);
        assert_eq!(s("tre-session"), Some(vec!["tre-session".into()]));
        assert_eq!(
            s("/usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland"),
            Some(vec!["/usr/lib/plasma-dbus-run-session-if-needed".into(), "/usr/bin/startplasma-wayland".into()])
        );
        assert_eq!(s(r#"sh -c "echo \"a b\" \$HOME""#), Some(vec!["sh".into(), "-c".into(), r#"echo "a b" $HOME"#.into()]));
        assert_eq!(s("app %U --pct 50%% "), Some(vec!["app".into(), "--pct".into(), "50%".into()]));
        assert_eq!(s(r#"a """#), Some(vec!["a".into(), "".into()]), "tham số rỗng trong ngoặc kép vẫn là một tham số");
        assert_eq!(s(r#"a "chưa đóng"#), None);
        assert_eq!(s("   "), None);
        assert_eq!(s("%f"), None);
    }

    #[test]
    fn session_files() {
        let has = |p: &str| p != "/usr/bin/khong-co";
        let plasma = "[Desktop Entry]\nExec=/usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland\nTryExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\nName=Plasma (Wayland)\nName[vi]=Plasma (Wayland) tiếng Việt\n";
        let s = parse("plasma", plasma, has).unwrap();
        assert_eq!(s.name, "Plasma (Wayland)", "chỉ lấy Name không kèm ngôn ngữ");
        assert_eq!(s.cmd.len(), 2);
        assert_eq!(
            s.env(),
            ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_DESKTOP=KDE", "XDG_CURRENT_DESKTOP=KDE", "DESKTOP_SESSION=plasma"]
        );
        let multi = parse("x", "[Desktop Entry]\nExec=x\nDesktopNames=sway;wlroots;\n", has).unwrap();
        assert_eq!(multi.env()[2], "XDG_CURRENT_DESKTOP=sway:wlroots");
        assert_eq!(multi.name, "x", "thiếu Name thì dùng tên file");
        let bare = parse("niri", "[Desktop Entry]\nName=Niri\nExec=niri-session\n", has).unwrap();
        assert_eq!(bare.env()[1], "XDG_SESSION_DESKTOP=niri");
        assert!(parse("a", "[Desktop Entry]\nName=A\nExec=a\nTryExec=/usr/bin/khong-co\n", has).is_none());
        assert!(parse("a", "[Desktop Entry]\nName=A\nExec=a\nHidden=true\n", has).is_none());
        assert!(parse("a", "[Desktop Entry]\nName=A\n", has).is_none(), "thiếu Exec");
        assert!(parse("a", "[Desktop Action x]\nExec=a\n", has).is_none(), "Exec của nhóm khác không tính");
    }

    #[test]
    fn tre_comes_first_and_earlier_dirs_win() {
        let root = std::env::temp_dir().join(format!("tre-greeter-sessions-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        for (dir, file, text) in [
            (&a, "plasma.desktop", "[Desktop Entry]\nName=Plasma (Wayland)\nExec=startplasma-wayland\n"),
            (&b, "plasma.desktop", "[Desktop Entry]\nName=Plasma cũ\nExec=old\n"),
            (&b, "tre.desktop", "[Desktop Entry]\nName=TRE\nExec=tre-session\n"),
            (&b, "gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=gnome-session\n"),
            (&b, "ghi-chu.txt", "không phải phiên"),
        ] {
            std::fs::create_dir_all(dir.join("wayland-sessions")).unwrap();
            std::fs::write(dir.join("wayland-sessions").join(file), text).unwrap();
        }
        let names: Vec<String> = load_from(&[a, b, root.join("khong-co")], |_| true).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["TRE", "GNOME", "Plasma (Wayland)"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
