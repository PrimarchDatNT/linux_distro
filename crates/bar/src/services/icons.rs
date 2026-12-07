//! Tìm biểu tượng theo tên trong theme biểu tượng (chuẩn freedesktop, bản đơn giản) và đọc ảnh
//! PNG hoặc SVG. Dùng cho khay ứng dụng chạy nền, khi app chỉ báo tên biểu tượng (IconName).
//!
//! Thứ tự tìm: thư mục riêng của app (IconThemePath), theme đang dùng (`gtk-icon-theme-name` trong
//! ~/.config/gtk-3.0/settings.ini), rồi breeze, Adwaita, hicolor, và /usr/share/pixmaps.
//!
//! Biểu tượng app trên tab cửa sổ (`IconFinder::for_apps`, `find_app_icon`): biểu tượng chính app
//! cài (hicolor, /usr/share/pixmaps) trước, không có thì của Papirus, rồi theme khác.
//!
//! Biểu tượng app (tab cửa sổ, menu ứng dụng) không lấy từ thư mục `Context=Status` của theme: đó là
//! biểu tượng một màu cho khay hệ thống, có tên trùng tên app (Papirus có `panel/file-manager.svg`,
//! nên app tên `file-manager` hiện thành biểu tượng khay thay vì hình app cài vào hicolor).
//!
//! Mỗi theme chỉ nhớ danh sách thư mục (theo `Directories` trong index.theme), không nhớ từng file:
//! theme lớn có hàng chục tới hàng trăm nghìn file (breeze 54 nghìn, Papirus 300 nghìn), nhớ hết
//! tốn cả trăm MB RAM. Tìm một tên là hỏi xem `tên.svg` / `tên.png` có trong từng thư mục không,
//! như GTK làm khi theme không có icon-theme.cache.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ui_kit::Icon;

/// Tên giả trong danh sách theme: thư mục /usr/share/pixmaps (ảnh app cài thẳng, không theo theme).
const PIXMAPS: &str = "/usr/share/pixmaps";

/// Biểu tượng chung cho cửa sổ không tìm ra biểu tượng của app (Papirus có cả hai).
const GENERIC_APP_ICONS: [&str; 2] = ["application-default-icon", "application-x-executable"];

#[derive(Default)]
pub struct IconFinder {
    /// Theo thư mục gốc (một theme, hoặc thư mục riêng của app): các thư mục có thể chứa ảnh.
    dirs: HashMap<PathBuf, Vec<PathBuf>>,
    themes: Vec<String>,
    /// Bỏ qua thư mục `Context=Status` (biểu tượng khay): khi tìm biểu tượng của app.
    skip_status: bool,
}

/// Cỡ biểu tượng đọc từ đường dẫn: thư mục dạng `48x48`, `48x48@2`, hoặc số trơn (`apps/22`).
fn size_from_path(path: &Path) -> u32 {
    for comp in path.components().rev().skip(1) {
        let s = comp.as_os_str().to_string_lossy();
        let base = s.split('@').next().unwrap_or("");
        if let Some((w, _)) = base.split_once('x') {
            if let Ok(n) = w.parse() {
                return n;
            }
        }
        if let Ok(n) = base.parse() {
            return n;
        }
        if base == "scalable" {
            return 0;
        }
    }
    0
}

/// Theme biểu tượng người dùng chọn trong GTK, nếu có.
fn gtk_theme() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    let text = std::fs::read_to_string(Path::new(&home).join(".config/gtk-3.0/settings.ini")).ok()?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("gtk-icon-theme-name"))
        .and_then(|rest| rest.trim().strip_prefix('='))
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

/// Các thư mục chứa theme biểu tượng.
fn icon_bases() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        bases.push(Path::new(&home).join(".local/share/icons"));
        bases.push(Path::new(&home).join(".icons"));
    }
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        bases.push(Path::new(d).join("icons"));
    }
    bases
}

/// Các thư mục có thể chứa ảnh trong `root`: theo `Directories` (và `ScaledDirectories`) của
/// index.theme nếu có (bỏ thư mục `Context=Status` nếu `skip_status`); không thì chính nó và các
/// thư mục con, sâu tối đa 4 tầng.
fn image_dirs(root: &Path, skip_status: bool) -> Vec<PathBuf> {
    if let Ok(text) = std::fs::read_to_string(root.join("index.theme")) {
        let status = if skip_status { status_dirs(&text) } else { Vec::new() };
        let listed: Vec<PathBuf> = text
            .lines()
            .filter_map(|l| l.strip_prefix("Directories=").or_else(|| l.strip_prefix("ScaledDirectories=")))
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|d| !d.is_empty() && !status.contains(d))
            .map(|d| root.join(d))
            .filter(|d| d.is_dir())
            .collect();
        if !listed.is_empty() {
            return listed;
        }
    }
    let mut out = Vec::new();
    walk_dirs(root, 4, &mut out);
    out
}

/// Tên các thư mục trong index.theme có `Context=Status` (mỗi thư mục là một nhóm `[tên]`).
fn status_dirs(index_theme: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut section = "";
    for line in index_theme.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if line.strip_prefix("Context=").is_some_and(|c| c.trim() == "Status") {
            out.push(section);
        }
    }
    out
}

fn walk_dirs(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    out.push(dir.to_path_buf());
    if depth == 0 {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else { return };
    // Loại file theo d_type, không stat từng file; chỉ liên kết mềm mới phải hỏi đích là gì.
    let mut subdirs: Vec<PathBuf> = read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && e.path().is_dir())))
        .map(|e| e.path())
        .collect();
    subdirs.sort();
    for d in subdirs {
        walk_dirs(&d, depth - 1, out);
    }
}

/// Thứ tự ưu tiên (nhỏ hơn là tốt hơn): SVG trước, gần cỡ cần nhất (SVG trong "scalable" coi như
/// đúng cỡ); rồi ảnh không nhỏ hơn cỡ cần, gần nhất; cuối cùng là ảnh nhỏ hơn, lớn nhất.
fn rank(svg: bool, size: u32, want: u32) -> (u32, u32) {
    if svg {
        (0, if size == 0 { 0 } else { size.abs_diff(want) })
    } else if size >= want {
        (1, size - want)
    } else {
        (2, want - size)
    }
}

impl IconFinder {
    pub fn new() -> Self {
        let mut themes = Vec::new();
        if let Some(t) = std::env::var("TRE_ICON_THEME").ok().or_else(gtk_theme) {
            themes.push(t);
        }
        for t in ["breeze-dark", "breeze", "Papirus-Dark", "Papirus", "Adwaita", "hicolor", PIXMAPS] {
            if !themes.iter().any(|x| x == t) {
                themes.push(t.to_string());
            }
        }
        Self { dirs: HashMap::new(), themes, skip_status: false }
    }

    /// Tìm biểu tượng app cho menu ứng dụng: theme đang dùng trước (Papirus vẽ lại biểu tượng của
    /// app), như [`IconFinder::new`], nhưng không lấy biểu tượng khay (`Context=Status`).
    pub fn for_menu() -> Self {
        Self { skip_status: true, ..Self::new() }
    }

    /// Tìm biểu tượng của app (cho tab cửa sổ): biểu tượng chính app cài vào hicolor hoặc
    /// /usr/share/pixmaps trước (đúng hình của app), rồi Papirus, theme đang dùng, các theme khác.
    pub fn for_apps() -> Self {
        let mut themes: Vec<String> = Vec::new();
        let configured = std::env::var("TRE_ICON_THEME").ok().or_else(gtk_theme);
        let order = ["hicolor", PIXMAPS, "Papirus-Dark", "Papirus"].into_iter().map(String::from).chain(configured).chain(
            ["breeze-dark", "breeze", "Adwaita"].into_iter().map(String::from),
        );
        for t in order {
            if !themes.contains(&t) {
                themes.push(t);
            }
        }
        Self { dirs: HashMap::new(), themes, skip_status: true }
    }

    /// Đường dẫn tới biểu tượng `name` hợp nhất với cỡ `want` (pixel).
    pub fn find(&mut self, name: &str, extra_dir: Option<&Path>, want: u32) -> Option<PathBuf> {
        if name.starts_with('/') {
            return Some(PathBuf::from(name)).filter(|p| p.is_file());
        }
        // Vài file .desktop ghi cả đuôi ảnh (Icon=foo.png).
        let name = name.strip_suffix(".png").or_else(|| name.strip_suffix(".svg")).unwrap_or(name);
        if name.is_empty() || name.contains('/') {
            return None;
        }
        let mut roots: Vec<PathBuf> = extra_dir.map(|d| vec![d.to_path_buf()]).unwrap_or_default();
        let bases = icon_bases();
        for theme in &self.themes {
            if theme == PIXMAPS {
                roots.push(PathBuf::from(PIXMAPS));
                continue;
            }
            for base in &bases {
                let d = base.join(theme);
                if d.is_dir() {
                    roots.push(d);
                }
            }
        }
        let (svg_file, png_file) = (format!("{name}.svg"), format!("{name}.png"));
        for root in roots {
            let skip_status = self.skip_status;
            let dirs = self.dirs.entry(root).or_insert_with_key(|root| image_dirs(root, skip_status));
            let mut best: Option<((u32, u32), PathBuf)> = None;
            for dir in dirs.iter() {
                for (file, svg) in [(&svg_file, true), (&png_file, false)] {
                    let path = dir.join(file);
                    if !path.is_file() {
                        continue;
                    }
                    let key = rank(svg, size_from_path(&path), want);
                    if best.as_ref().is_none_or(|(k, _)| key < *k) {
                        best = Some((key, path));
                    }
                }
            }
            if let Some((_, path)) = best {
                return Some(path);
            }
        }
        None
    }

    /// Đọc biểu tượng `name` ở cỡ `want`. Biểu tượng "-symbolic" (vẽ một màu, theme để màu xám
    /// đậm cho nền sáng) được tô lại bằng màu chữ của thanh để đọc được trên nền tối.
    pub fn load(&mut self, name: &str, extra_dir: Option<&Path>, want: u32) -> Option<Icon> {
        let path = self.find(name, extra_dir, want)?;
        load_path(&path, want)
    }

    /// Đường dẫn biểu tượng cho cửa sổ có `app_id`: biểu tượng ghi trong file .desktop của app
    /// (`icon_names`, xem `desktop::icon_map`), không có thì biểu tượng tên đúng app_id, cuối cùng
    /// biểu tượng chung của Papirus. Dùng finder tạo bằng `for_apps`.
    pub fn find_app_icon(&mut self, app_id: &str, icon_names: &HashMap<String, String>, want: u32) -> Option<PathBuf> {
        let mut names: Vec<String> = Vec::new();
        if let Some(n) = crate::model::apps::icon_for(app_id, icon_names) {
            names.push(n.to_string());
        }
        let tail = app_id.rsplit('.').next().unwrap_or(app_id);
        for n in [app_id.to_string(), app_id.to_lowercase(), tail.to_lowercase()] {
            if !n.is_empty() && !names.contains(&n) {
                names.push(n);
            }
        }
        names.extend(GENERIC_APP_ICONS.iter().map(|s| s.to_string()));
        names.iter().find_map(|n| self.find(n, None, want))
    }

    /// Như `load_app_icon`, kèm cờ: đây có phải biểu tượng của chính app không (sai khi không tìm ra
    /// gì, hoặc chỉ ra biểu tượng chung `GENERIC_APP_ICONS`; lần tìm sau có thể ra hình đúng, khi file
    /// .desktop hay biểu tượng của app vừa được cài).
    pub fn load_app_icon_own(&mut self, app_id: &str, icon_names: &HashMap<String, String>, want: u32) -> (Option<Icon>, bool) {
        match self.find_app_icon(app_id, icon_names, want) {
            Some(path) => (load_path(&path, want), !is_generic_app_icon(&path)),
            None => (None, false),
        }
    }

    /// Đọc biểu tượng cho cửa sổ có `app_id` (xem `find_app_icon`).
    pub fn load_app_icon(&mut self, app_id: &str, icon_names: &HashMap<String, String>, want: u32) -> Option<Icon> {
        let path = self.find_app_icon(app_id, icon_names, want)?;
        load_path(&path, want)
    }
}

/// Ảnh này là biểu tượng chung (không phải hình riêng của app nào).
fn is_generic_app_icon(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| GENERIC_APP_ICONS.contains(&s))
}

/// Đọc ảnh biểu tượng; biểu tượng "-symbolic" (vẽ một màu, theme để màu xám đậm cho nền sáng) được
/// tô lại bằng màu chữ của thanh để đọc được trên nền tối.
pub fn load_path(path: &Path, want: u32) -> Option<Icon> {
    let mut icon = load_file(path, want)?;
    if path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.ends_with("-symbolic")) {
        tint(&mut icon, SYMBOLIC_RGB);
    }
    Some(icon)
}

/// Màu tô biểu tượng symbolic: màu chữ chính của thanh (#EDF0F5).
const SYMBOLIC_RGB: [u8; 3] = [0xed, 0xf0, 0xf5];

/// Tô cả ảnh một màu, giữ nguyên độ trong suốt (ảnh đã nhân sẵn alpha).
fn tint(icon: &mut Icon, rgb: [u8; 3]) {
    for px in icon.rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for i in 0..3 {
            px[i] = ((rgb[i] as u32 * a + 127) / 255) as u8;
        }
    }
}

/// Đọc một file PNG hoặc SVG thành ảnh (SVG vẽ ở cỡ `want`).
pub fn load_file(path: &Path, want: u32) -> Option<Icon> {
    let data = std::fs::read(path).ok()?;
    if path.extension().and_then(|e| e.to_str()) == Some("svg") {
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
        let size = tree.size();
        let k = want as f32 / size.width().max(size.height());
        let (w, h) = (((size.width() * k).round() as u32).max(1), ((size.height() * k).round() as u32).max(1));
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
        // tiny-skia đã nhân sẵn độ trong suốt, đúng dạng Icon cần.
        return Some(Icon { w, h, rgba: pixmap.take() });
    }
    decode_png(data)
}

/// Đọc ảnh PNG (mọi kiểu màu trừ bảng màu) thành `Icon`.
pub fn decode_png(data: Vec<u8>) -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..(w * h * 4) as usize].to_vec(),
        png::ColorType::GrayscaleAlpha => buf[..(w * h * 2) as usize].chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Rgb => buf[..(w * h * 3) as usize].chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buf[..(w * h) as usize].iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Icon::from_straight_rgba(w, h, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_from_theme_paths() {
        assert_eq!(size_from_path(Path::new("/usr/share/icons/hicolor/48x48/apps/steam.png")), 48);
        assert_eq!(size_from_path(Path::new("/usr/share/icons/hicolor/24x24@2/apps/x.png")), 24);
        assert_eq!(size_from_path(Path::new("/usr/share/icons/breeze/apps/22/telegram.svg")), 22);
        assert_eq!(size_from_path(Path::new("/usr/share/icons/hicolor/scalable/apps/x.svg")), 0);
    }

    #[test]
    fn finds_and_loads_png_and_svg_from_a_theme_dir() {
        let dir = std::env::temp_dir().join(format!("icons-test-{}", std::process::id()));
        let png_dir = dir.join("32x32/apps");
        let svg_dir = dir.join("scalable/apps");
        std::fs::create_dir_all(&png_dir).unwrap();
        std::fs::create_dir_all(&svg_dir).unwrap();
        // PNG 2×2 đỏ đục.
        {
            let f = std::fs::File::create(png_dir.join("do.png")).unwrap();
            let mut e = png::Encoder::new(f, 2, 2);
            e.set_color(png::ColorType::Rgba);
            e.write_header().unwrap().write_image_data(&[255, 0, 0, 255].repeat(4)).unwrap();
        }
        std::fs::write(
            svg_dir.join("vuong.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#41c77c"/></svg>"##,
        )
        .unwrap();
        let mut f = IconFinder::default();
        let red = f.load("do", Some(&dir), 32).unwrap();
        assert_eq!((red.w, red.h, &red.rgba[..4]), (2, 2, &[255, 0, 0, 255][..]));
        let sq = f.load("vuong", Some(&dir), 24).unwrap();
        assert_eq!((sq.w, sq.h), (24, 24));
        assert_eq!(&sq.rgba[..4], &[0x41, 0xc7, 0x7c, 255]);
        assert!(f.load("khong-co", Some(&dir), 24).is_none());
        // Bản symbolic (vẽ xám đậm) được tô lại màu chữ sáng, giữ độ trong suốt.
        std::fs::write(
            svg_dir.join("ban-phim-symbolic.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#2e3436" fill-opacity="0.5"/></svg>"##,
        )
        .unwrap();
        // File mới thêm vào thư mục đã biết cũng tìm thấy (chỉ nhớ thư mục, không nhớ file).
        let sym = f.load("ban-phim-symbolic", Some(&dir), 16).unwrap();
        let a = sym.rgba[3];
        assert!((126..=129).contains(&a), "alpha {a}");
        assert_eq!(sym.rgba[0], ((0xed * a as u32 + 127) / 255) as u8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_svg_that_only_wraps_a_png_is_drawn() {
        // Như biểu tượng nhiều app (Electron, AppImage, Claude Sessions): SVG chỉ có một ảnh PNG nhúng
        // (data:image/png;base64), ở đây PNG 2×2 màu đỏ. Thiếu tính năng raster-images của resvg thì
        // ảnh trống trơn.
        let dir = std::env::temp_dir().join(format!("icons-raster-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2"><image width="2" height="2" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR42mN45uf0H4QZYAwAWAgJ1UdUWikAAAAASUVORK5CYII="/></svg>"##,
        )
        .unwrap();
        let icon = load_file(&path, 16).unwrap();
        let mid = ((8 * 16 + 8) * 4) as usize;
        assert_eq!(&icon.rgba[mid..mid + 4], &[0xe6, 0x4e, 0x42, 0xff]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follows_index_theme_and_prefers_the_closest_svg() {
        let dir = std::env::temp_dir().join(format!("icons-theme-test-{}", std::process::id()));
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"##;
        for sub in ["apps/16", "apps/32", "khong-khai-bao"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join("app.svg"), svg).unwrap();
        }
        std::fs::write(dir.join("khong-khai-bao/chi-o-day.svg"), svg).unwrap();
        std::fs::write(dir.join("index.theme"), "[Icon Theme]\nName=Thu\nDirectories=apps/16,apps/32,apps/48\n").unwrap();
        let mut f = IconFinder::default();
        assert_eq!(f.find("app", Some(&dir), 32), Some(dir.join("apps/32/app.svg")));
        assert_eq!(f.find("app", Some(&dir), 16), Some(dir.join("apps/16/app.svg")));
        assert_eq!(f.find("app.svg", Some(&dir), 16), Some(dir.join("apps/16/app.svg")), "Icon= có đuôi ảnh");
        assert_eq!(f.find("chi-o-day", Some(&dir), 16), None, "thư mục không khai báo trong index.theme");
        assert_eq!(f.find("../apps/16/app", Some(&dir), 16), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_icons_skip_tray_icons_with_the_same_name() {
        // Như Papirus: `panel/file-manager.svg` (biểu tượng khay) trùng tên app `file-manager`, có
        // hình thật trong hicolor.
        let dir = std::env::temp_dir().join(format!("icons-status-test-{}", std::process::id()));
        let (theme, hicolor) = (dir.join("Papirus"), dir.join("hicolor"));
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"##;
        for d in [theme.join("22x22/panel"), theme.join("48x48/apps"), hicolor.join("scalable/apps")] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(theme.join("22x22/panel/file-manager.svg"), svg).unwrap();
        std::fs::write(theme.join("48x48/apps/firefox.svg"), svg).unwrap();
        std::fs::write(hicolor.join("scalable/apps/file-manager.svg"), svg).unwrap();
        std::fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nName=Papirus\nDirectories=22x22/panel,48x48/apps\n\n\
             [22x22/panel]\nContext=Status\nSize=22\nType=Fixed\n\n[48x48/apps]\nContext=Applications\nSize=48\n",
        )
        .unwrap();
        let find = |f: &mut IconFinder, name: &str| {
            [&theme, &hicolor].into_iter().find_map(|root| f.find(name, Some(root), 48))
        };
        let mut menu = IconFinder { skip_status: true, ..IconFinder::default() };
        assert_eq!(find(&mut menu, "file-manager"), Some(hicolor.join("scalable/apps/file-manager.svg")));
        assert_eq!(find(&mut menu, "firefox"), Some(theme.join("48x48/apps/firefox.svg")), "theme vẫn vẽ lại app");
        let mut tray = IconFinder::default();
        assert_eq!(find(&mut tray, "file-manager"), Some(theme.join("22x22/panel/file-manager.svg")), "khay vẫn dùng");
        assert_eq!(status_dirs("[a]\nContext=Status\n[b]\nContext=Applications\n"), vec!["a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_fallback_is_not_the_apps_own_icon() {
        assert!(is_generic_app_icon(Path::new("/usr/share/icons/Papirus/64x64/apps/application-x-executable.svg")));
        assert!(is_generic_app_icon(Path::new("/x/48x48/apps/application-default-icon.png")));
        assert!(!is_generic_app_icon(Path::new("/home/u/.local/share/icons/hicolor/scalable/apps/claude-sessions.svg")));
    }

    /// Đo RAM và thời gian tìm biểu tượng trong các theme thật của máy (một tên không có thì phải
    /// duyệt hết). Chạy tay: `cargo test -p bar --release icon_lookup_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn icon_lookup_cost() {
        fn rss_kb() -> i64 {
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            status
                .lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
                .unwrap_or(0)
        }
        let before = rss_kb();
        let start = std::time::Instant::now();
        let mut f = IconFinder::new();
        let names = ["firefox", "org.kde.dolphin", "utilities-terminal", "fcitx", "steam", "khong-co-bieu-tuong-nay"];
        let found: Vec<Option<PathBuf>> = names.iter().map(|n| f.find(n, None, 32)).collect();
        let first = start.elapsed();
        let start = std::time::Instant::now();
        for n in names {
            f.find(n, None, 32);
        }
        eprintln!("{found:#?}\nlần đầu {first:?}, lần sau {:?}, RAM +{} kB", start.elapsed(), rss_kb() - before);
    }
}
