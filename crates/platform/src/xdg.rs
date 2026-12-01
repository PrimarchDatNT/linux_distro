//! Thư mục theo chuẩn XDG Base Directory: biến môi trường rỗng coi như chưa đặt.

use std::ffi::OsString;
use std::path::PathBuf;

/// Tên thư mục riêng của distro trong các thư mục XDG.
pub const APP_DIR: &str = "linux-distro";

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// `$NAME` nếu có và không rỗng, không thì `$HOME/<fallback>`.
fn home_dir(get: &impl Fn(&str) -> Option<OsString>, name: &str, fallback: &str) -> Option<PathBuf> {
    get(name).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| get("HOME").map(|h| PathBuf::from(h).join(fallback)))
}

/// Danh sách thư mục cách nhau bằng `:` trong `$NAME`, không có (hoặc rỗng, hoặc không phải UTF-8)
/// thì `default`.
fn dir_list(get: &impl Fn(&str) -> Option<OsString>, name: &str, default: &str) -> Vec<PathBuf> {
    let list = get(name).and_then(|v| v.into_string().ok()).filter(|v| !v.is_empty()).unwrap_or_else(|| default.into());
    list.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect()
}

/// `$XDG_CONFIG_HOME`, hoặc `~/.config`.
pub fn config_home() -> Option<PathBuf> {
    config_home_from(env)
}

pub fn config_home_from(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir(&get, "XDG_CONFIG_HOME", ".config")
}

/// `$XDG_CONFIG_DIRS`, hoặc `/etc/xdg`.
pub fn config_dirs() -> Vec<PathBuf> {
    config_dirs_from(env)
}

pub fn config_dirs_from(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    dir_list(&get, "XDG_CONFIG_DIRS", "/etc/xdg")
}

/// `$XDG_DATA_HOME`, hoặc `~/.local/share`.
pub fn data_home() -> Option<PathBuf> {
    data_home_from(env)
}

pub fn data_home_from(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir(&get, "XDG_DATA_HOME", ".local/share")
}

/// `$XDG_DATA_DIRS`, hoặc `/usr/local/share:/usr/share`.
pub fn data_dirs() -> Vec<PathBuf> {
    data_dirs_from(env)
}

pub fn data_dirs_from(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    dir_list(&get, "XDG_DATA_DIRS", "/usr/local/share:/usr/share")
}

/// `$XDG_STATE_HOME`, hoặc `~/.local/state`.
pub fn state_home() -> Option<PathBuf> {
    state_home_from(env)
}

pub fn state_home_from(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir(&get, "XDG_STATE_HOME", ".local/state")
}

/// Thư mục cấu hình của distro: `~/.config/linux-distro`.
pub fn app_config_dir() -> Option<PathBuf> {
    config_home().map(|c| c.join(APP_DIR))
}

/// Thư mục trạng thái của distro: `~/.local/state/linux-distro`.
pub fn app_state_dir() -> Option<PathBuf> {
    state_home().map(|s| s.join(APP_DIR))
}

/// File cấu hình của KDE (`~/.config/kdeglobals`): kiểu chữ, terminal mặc định…
pub fn kdeglobals() -> Option<PathBuf> {
    config_home().map(|c| c.join("kdeglobals"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(list: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| list.iter().find(|(k, _)| *k == name).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn empty_variables_fall_back_to_home() {
        let get = vars(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", ""), ("XDG_DATA_HOME", "/d")]);
        assert_eq!(config_home_from(&get), Some(PathBuf::from("/home/a/.config")));
        assert_eq!(data_home_from(&get), Some(PathBuf::from("/d")));
        assert_eq!(state_home_from(&get), Some(PathBuf::from("/home/a/.local/state")));
        assert_eq!(config_home_from(vars(&[])), None, "không có HOME thì không đoán");
    }

    #[test]
    fn dir_lists_skip_empty_parts_and_default() {
        let get = vars(&[("XDG_DATA_DIRS", "/a::/b:"), ("XDG_CONFIG_DIRS", "")]);
        assert_eq!(data_dirs_from(&get), [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(config_dirs_from(&get), [PathBuf::from("/etc/xdg")]);
        assert_eq!(data_dirs_from(vars(&[])), [PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")]);
    }
}
