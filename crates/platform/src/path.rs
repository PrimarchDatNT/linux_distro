//! Tìm chương trình trong `PATH`.

use std::path::{Path, PathBuf};

/// Đường dẫn tới chương trình `name` trong `PATH`.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Có chương trình `name` (đường dẫn tuyệt đối, hoặc tên tìm trong `PATH`).
pub fn program_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    find_in_path(name).is_some()
}
