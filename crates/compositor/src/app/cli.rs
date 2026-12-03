//! Tham số dòng lệnh của compositor (`tre`, xem đầu main.rs).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::PathBuf;

use crate::domain::input::Mod;

/// Thanh bar mở cùng compositor.
#[derive(Clone, Debug, PartialEq)]
pub enum BarChoice {
    /// Chương trình đi kèm (cạnh file chạy này, trong PATH, hoặc lúc dựng bằng cargo).
    Companion,
    /// `--bar đường/dẫn`.
    Path(PathBuf),
    /// `--no-bar` (hoặc `--bar` thiếu đường dẫn).
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    /// Chạy thẳng trên phần cứng (udev), không thì chạy lồng (winit).
    pub hardware: bool,
    mod_key: Option<Mod>,
    /// `-c lệnh`: chạy sẵn lệnh này.
    pub command: Option<String>,
    pub bar: BarChoice,
    /// `--greeter đường/dẫn`: chạy làm màn hình đăng nhập (greetd): chỉ mở chương trình này, không
    /// thanh bar, không app tự khởi động, không phím tắt; nó thoát thì compositor thoát theo.
    pub greeter: Option<PathBuf>,
}

impl Args {
    /// Đọc tham số `args` (không có tên chương trình). `nested`: đang ở trong một desktop khác
    /// (có `WAYLAND_DISPLAY` hoặc `DISPLAY`), khi đó mặc định chạy lồng.
    pub fn parse(args: impl IntoIterator<Item = String>, nested: bool) -> Result<Self, String> {
        let mut out = Args { hardware: !nested, mod_key: None, command: None, bar: BarChoice::Companion, greeter: None };
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            match a.as_str() {
                "--backend" => match args.next().as_deref() {
                    Some("udev") => out.hardware = true,
                    Some("winit") => out.hardware = false,
                    other => return Err(format!("--backend cần 'udev' hoặc 'winit', nhận được {other:?}")),
                },
                "--mod" => match args.next().as_deref() {
                    Some("super") => out.mod_key = Some(Mod::Super),
                    Some("alt") => out.mod_key = Some(Mod::Alt),
                    other => return Err(format!("--mod cần 'alt' hoặc 'super', nhận được {other:?}")),
                },
                "-c" | "--command" => out.command = args.next(),
                "--bar" => out.bar = args.next().map_or(BarChoice::None, |p| BarChoice::Path(p.into())),
                "--no-bar" => out.bar = BarChoice::None,
                "--greeter" => match args.next() {
                    Some(p) if !p.is_empty() => out.greeter = Some(p.into()),
                    _ => return Err("--greeter cần đường dẫn tới chương trình màn hình đăng nhập".into()),
                },
                other => return Err(format!("Không hiểu tham số: {other}")),
            }
        }
        if out.greeter.is_some() {
            // Màn hình đăng nhập không có thanh bar, không chạy lệnh nào khác.
            out.bar = BarChoice::None;
            out.command = None;
        }
        Ok(out)
    }

    /// Phím chính cho phím tắt. Chạy lồng thì desktop bên ngoài giữ phím Super, nên mặc định Alt.
    pub fn mod_key(&self) -> Mod {
        self.mod_key.unwrap_or(if self.hardware { Mod::Super } else { Mod::Alt })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str], nested: bool) -> Result<Args, String> {
        Args::parse(args.iter().map(|s| s.to_string()), nested)
    }

    #[test]
    fn defaults_follow_where_it_runs() {
        let tty = parse(&[], false).unwrap();
        assert!(tty.hardware);
        assert_eq!(tty.mod_key(), Mod::Super);
        assert_eq!(tty.bar, BarChoice::Companion);
        let nested = parse(&[], true).unwrap();
        assert!(!nested.hardware);
        assert_eq!(nested.mod_key(), Mod::Alt, "desktop bên ngoài giữ Super");
    }

    #[test]
    fn flags() {
        let a = parse(&["--backend", "udev", "--mod", "alt", "-c", "foot", "--bar", "/x/bar"], true).unwrap();
        assert!(a.hardware);
        assert_eq!(a.mod_key(), Mod::Alt);
        assert_eq!(a.command.as_deref(), Some("foot"));
        assert_eq!(a.bar, BarChoice::Path("/x/bar".into()));
        assert_eq!(parse(&["--no-bar"], true).unwrap().bar, BarChoice::None);
        assert!(parse(&["--backend", "x11"], true).is_err());
        assert!(parse(&["--gì-đó"], true).is_err());
    }

    #[test]
    fn greeter_runs_alone() {
        let a = parse(&["--backend", "udev", "--greeter", "/usr/bin/tre-greeter", "-c", "foot"], false).unwrap();
        assert_eq!(a.greeter, Some(PathBuf::from("/usr/bin/tre-greeter")));
        assert_eq!(a.bar, BarChoice::None, "không thanh bar");
        assert_eq!(a.command, None, "không lệnh nào khác");
        assert!(parse(&["--greeter"], false).is_err());
        assert!(parse(&["--greeter", ""], false).is_err());
        assert_eq!(parse(&[], false).unwrap().greeter, None);
    }
}
