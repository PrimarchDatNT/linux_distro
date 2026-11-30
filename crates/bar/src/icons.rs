//! Tìm biểu tượng theo tên trong theme biểu tượng (chuẩn freedesktop, bản đơn giản) và đọc ảnh
//! PNG hoặc SVG. Dùng cho khay ứng dụng chạy nền, khi app chỉ báo tên biểu tượng (IconName).
//!
//! Thứ tự tìm: thư mục riêng của app (IconThemePath), theme đang dùng (`gtk-icon-theme-name` trong
//! ~/.config/gtk-3.0/settings.ini), rồi breeze, Adwaita, hicolor, và /usr/share/pixmaps. Mỗi theme
//! được duyệt một lần rồi nhớ lại (tên → các file và cỡ).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::traymodel::Icon;

#[derive(Clone, Debug)]
struct Entry {
    path: PathBuf,
    /// Cỡ theo tên thư mục (48x48, 22…); 0 nếu là ảnh co giãn (SVG trong "scalable").
    size: u32,
    svg: bool,
}

#[derive(Default)]
pub struct IconFinder {
    /// Theo thư mục gốc đã duyệt: tên biểu tượng → các file.
    indexes: HashMap<PathBuf, HashMap<String, Vec<Entry>>>,
    themes: Vec<String>,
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

fn walk(dir: &Path, depth: u32, out: &mut HashMap<String, Vec<Entry>>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                walk(&path, depth - 1, out);
            }
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "png" && ext != "svg" {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let size = size_from_path(&path);
        out.entry(stem.to_string()).or_default().push(Entry { svg: ext == "svg", size, path });
    }
}

impl IconFinder {
    pub fn new() -> Self {
        let mut themes = Vec::new();
        if let Some(t) = std::env::var("LINUX_DISTRO_ICON_THEME").ok().or_else(gtk_theme) {
            themes.push(t);
        }
        for t in ["breeze-dark", "breeze", "Papirus-Dark", "Papirus", "Adwaita", "hicolor"] {
            if !themes.iter().any(|x| x == t) {
                themes.push(t.to_string());
            }
        }
        Self { indexes: HashMap::new(), themes }
    }

    fn index(&mut self, dir: &Path) -> &HashMap<String, Vec<Entry>> {
        self.indexes.entry(dir.to_path_buf()).or_insert_with(|| {
            let mut map = HashMap::new();
            walk(dir, 4, &mut map);
            map
        })
    }

    /// Đường dẫn tới biểu tượng `name` hợp nhất với cỡ `want` (pixel).
    pub fn find(&mut self, name: &str, extra_dir: Option<&Path>, want: u32) -> Option<PathBuf> {
        if name.starts_with('/') {
            return Some(PathBuf::from(name)).filter(|p| p.is_file());
        }
        let mut dirs: Vec<PathBuf> = extra_dir.map(|d| vec![d.to_path_buf()]).unwrap_or_default();
        let bases = icon_bases();
        for theme in self.themes.clone() {
            for base in &bases {
                let d = base.join(&theme);
                if d.is_dir() {
                    dirs.push(d);
                }
            }
        }
        dirs.push(PathBuf::from("/usr/share/pixmaps"));
        for dir in dirs {
            let Some(entries) = self.index(&dir).get(name) else { continue };
            // SVG hoặc ảnh không nhỏ hơn cỡ cần trước; trong đó lấy cỡ gần nhất.
            let best = entries.iter().min_by_key(|e| {
                if e.svg {
                    (0, 0)
                } else if e.size >= want {
                    (1, e.size - want)
                } else {
                    (2, want - e.size)
                }
            });
            if let Some(e) = best {
                return Some(e.path.clone());
            }
        }
        None
    }

    /// Đọc biểu tượng `name` ở cỡ `want`. Biểu tượng "-symbolic" (vẽ một màu, theme để màu xám
    /// đậm cho nền sáng) được tô lại bằng màu chữ của thanh để đọc được trên nền tối.
    pub fn load(&mut self, name: &str, extra_dir: Option<&Path>, want: u32) -> Option<Icon> {
        let path = self.find(name, extra_dir, want)?;
        let mut icon = load_file(&path, want)?;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
        if stem.ends_with("-symbolic") {
            tint(&mut icon, SYMBOLIC_RGB);
        }
        Some(icon)
    }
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
        let mut f = IconFinder { indexes: HashMap::new(), themes: vec![] };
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
        // Thư mục đã được duyệt và nhớ lại ở trên: dùng bộ tìm mới để thấy file vừa thêm.
        let mut f = IconFinder { indexes: HashMap::new(), themes: vec![] };
        let sym = f.load("ban-phim-symbolic", Some(&dir), 16).unwrap();
        let a = sym.rgba[3];
        assert!((126..=129).contains(&a), "alpha {a}");
        assert_eq!(sym.rgba[0], ((0xed * a as u32 + 127) / 255) as u8);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
