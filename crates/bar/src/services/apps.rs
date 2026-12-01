//! Đọc danh sách ứng dụng của máy (`~/.local/share/applications`, `/usr/share/applications`…) và số
//! lần mở từng app (`~/.local/state/linux-distro/launcher-counts`).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::model::apps::{App, fold, parse};

/// Các thư mục `applications`, ưu tiên trước: của người dùng, rồi của hệ thống.
fn app_dirs() -> Vec<PathBuf> {
    platform::xdg::data_home().into_iter().chain(platform::xdg::data_dirs()).map(|d| d.join("applications")).collect()
}

/// Đọc mọi app trong `dirs` (cả thư mục con: `kde/x.desktop` có mã `kde-x.desktop`). File cùng mã ở
/// thư mục đứng trước che file ở thư mục sau, kể cả khi nó ẩn app đi.
pub fn load_from(dirs: &[PathBuf], langs: &[String]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect_files(dir, dir, &mut files);
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(app) = std::fs::read_to_string(&path).ok().and_then(|t| parse(&id, &t, langs)) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| fold(&a.name));
    apps
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('/', "-");
            out.push((rel, path));
        }
    }
}

/// Mọi app của máy, tên tiếng Anh (giao diện DE dùng tiếng Anh).
pub fn load_all() -> Vec<App> {
    load_from(&app_dirs(), &[])
}


/// File ghi số lần mở từng app.
fn counts_path() -> Option<PathBuf> {
    platform::xdg::app_state_dir().map(|d| d.join("launcher-counts"))
}

/// Số lần mở từng app (mỗi dòng `mã<TAB>số`).
pub fn load_counts() -> HashMap<String, u32> {
    let text = counts_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (id, n) = l.split_once('\t')?;
            Some((id.to_string(), n.trim().parse().ok()?))
        })
        .collect()
}

pub fn save_counts(counts: &HashMap<String, u32>) {
    let Some(path) = counts_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut lines: Vec<String> = counts.iter().map(|(id, n)| format!("{id}\t{n}")).collect();
    lines.sort();
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn langs() -> Vec<String> {
        vec!["vi_VN".into(), "vi".into()]
    }

    #[test]
    fn user_files_override_system_ones_and_subdirs_get_prefixed_ids() {
        let base = std::env::temp_dir().join(format!("apps-test-{}", std::process::id()));
        let (user, system) = (base.join("user"), base.join("system"));
        std::fs::create_dir_all(user.join("kde")).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let entry = |name: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n");
        std::fs::write(system.join("a.desktop"), entry("A hệ thống")).unwrap();
        std::fs::write(system.join("b.desktop"), entry("B")).unwrap();
        std::fs::write(user.join("a.desktop"), entry("A của tôi")).unwrap();
        std::fs::write(user.join("kde/c.desktop"), entry("C")).unwrap();
        std::fs::write(user.join("b.desktop"), entry("B") + "NoDisplay=true\n").unwrap();
        let apps = load_from(&[user, system], &langs());
        let got: Vec<(&str, &str)> = apps.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        assert_eq!(got, [("a.desktop", "A của tôi"), ("kde-c.desktop", "C")], "b bị người dùng ẩn");
        let _ = std::fs::remove_dir_all(&base);
    }
}
