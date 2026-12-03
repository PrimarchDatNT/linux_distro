//! Nhớ người dùng và phiên của lần đăng nhập trước (`~/.local/state/tre/greeter` của tài khoản
//! greeter; script `tre-greeter-session` đặt thư mục này ở `/var/lib/tre-greeter`).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    pub user: Option<String>,
    /// Mã phiên (tên file `.desktop` bỏ đuôi).
    pub session: Option<String>,
}

impl Memory {
    pub fn parse(text: &str) -> Self {
        let mut m = Self::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("user", v)) if !v.is_empty() => m.user = Some(v.to_string()),
                Some(("session", v)) if !v.is_empty() => m.session = Some(v.to_string()),
                _ => {}
            }
        }
        m
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (key, value) in [("user", &self.user), ("session", &self.session)] {
            if let Some(v) = value.as_deref().filter(|v| !v.contains('\n')) {
                out.push_str(&format!("{key}={v}\n"));
            }
        }
        out
    }

    pub fn path() -> Option<PathBuf> {
        platform::xdg::app_state_dir().map(|d| d.join("greeter"))
    }

    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Ghi lại (ghi file tạm rồi đổi tên). Không ghi được thì thôi: lần sau chọn mặc định.
    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Err(e) = write(&path, &self.render()) {
            eprintln!("Không ghi được {}: {e}", path.display());
        }
    }
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("không có thư mục"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".greeter.{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let m = Memory { user: Some("datnt".into()), session: Some("tre".into()) };
        assert_eq!(m.render(), "user=datnt\nsession=tre\n");
        assert_eq!(Memory::parse(&m.render()), m);
        assert_eq!(Memory::parse("rác\nuser=\nsession=plasma\n"), Memory { user: None, session: Some("plasma".into()) });
        assert_eq!(Memory::default().render(), "");
    }
}
