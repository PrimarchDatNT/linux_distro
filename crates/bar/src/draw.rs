//! Vẽ thanh bar lên một ảnh bằng CPU. Dùng chung cho bản chạy thật (layer-shell) và bản xem
//! trước PNG. Toạ độ trong file này tính bằng pixel logic, nhân `scale` khi vẽ.

use ipc::{State, WindowInfo};
use textrender::{Canvas, Font, Renderer, Rgb, Settings};

/// Chiều cao thanh bar, kể cả đường kẻ 1 px bên dưới. Cũng là vùng bar giữ riêng trên màn hình.
pub const HEIGHT: u32 = 34;

// Bảng màu Materia Manjaro, giống shell.
const PAGE: Rgb = [0x1d, 0x1d, 0x1d];
const RAISE: Rgb = [0x30, 0x30, 0x30];
const HOVER: Rgb = [0x38, 0x38, 0x38];
const LINE: Rgb = [0x3a, 0x3a, 0x3a];
const FG: Rgb = [0xed, 0xf0, 0xf5];
const MUTED: Rgb = [0xa0, 0xaa, 0xab];
const ACCENT: Rgb = [0x41, 0xc7, 0x7c];
const ON_ACCENT: Rgb = PAGE;
const BLUE: Rgb = [0x47, 0x85, 0xeb];
const PURPLE: Rgb = [0x90, 0x59, 0xc8];
const YELLOW: Rgb = [0xf9, 0xa5, 0x5b];
const RED: Rgb = [0xe6, 0x4e, 0x42];
/// Chữ của tab cửa sổ đang thu nhỏ.
const DIM: Rgb = [0x6a, 0x72, 0x73];

const ICON_FULL: &str = "\u{f2d0}";
const ICON_SPLIT: &str = "\u{f0db}";
const ICON_FLOAT: &str = "\u{f24d}";
const ICON_CLOSE: &str = "\u{f00d}";
const ICON_LOCK: &str = "\u{f023}";

const PILL_H: f32 = 24.0;
const PILL_Y: f32 = (HEIGHT as f32 - 1.0 - PILL_H) / 2.0;
const TITLE_MAX: f32 = 150.0;

/// Chỗ bấm trên thanh bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Desk(u8),
    Tab(u64),
    Close(u64),
    Terminal,
    Lock,
}

/// Một vùng bấm được, theo chiều ngang (bar cao một hàng nên không cần chiều dọc).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x0: f32,
    pub x1: f32,
    pub hit: Hit,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn hit_test(regions: &[Region], x: f32) -> Option<Hit> {
    regions.iter().find(|r| x >= r.x0 && x < r.x1).map(|r| r.hit)
}

pub struct Fonts {
    regular: Renderer,
    bold: Renderer,
}

impl Fonts {
    /// RobotoMono Nerd Font Propo (có biểu tượng), không có thì một font đơn cách thường gặp.
    pub fn load() -> Option<Self> {
        let s = Settings::RECOMMENDED;
        if let Some(regular) = Font::find("RobotoMonoNerdFontPropo-Regular.ttf") {
            let bold = Font::find("RobotoMonoNerdFontPropo-Bold.ttf").unwrap_or_else(|| regular.clone());
            return Some(Self { regular: Renderer::new(regular, s), bold: Renderer::new(bold, s) });
        }
        let fallback = ["DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf", "NotoSansMono-Regular.ttf", "LiberationMono-Regular.ttf"]
            .iter()
            .find_map(|f| Font::find(f))?;
        eprintln!("Không có RobotoMono Nerd Font Propo: dùng font dự phòng, biểu tượng sẽ không hiện.");
        Some(Self { regular: Renderer::new(fallback.clone(), s), bold: Renderer::new(fallback, s) })
    }
}

/// Những gì cần để vẽ một khung hình của thanh bar.
pub struct Frame<'a> {
    pub state: &'a State,
    pub clock: &'a str,
    pub hover: Option<Hit>,
}

/// Biểu tượng và màu theo app_id của cửa sổ.
fn app_glyph(app_id: &str) -> (&'static str, Rgb) {
    let id = app_id.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| id.contains(k));
    if has(&["foot", "alacritty", "kitty", "terminal", "wezterm", "ghostty", "konsole"]) {
        ("\u{f120}", ACCENT)
    } else if has(&["firefox", "chrom", "brave", "browser", "epiphany"]) {
        ("\u{f0ac}", BLUE)
    } else if has(&["code", "zed", "nvim", "helix", "editor", "kate"]) {
        ("\u{f121}", PURPLE)
    } else if has(&["nautilus", "thunar", "dolphin", "files", "nemo", "pcmanfm"]) {
        ("\u{f07b}", YELLOW)
    } else if has(&["spotify", "music", "rhythmbox", "audacious"]) {
        ("\u{f001}", RED)
    } else {
        (ICON_FULL, MUTED)
    }
}

fn display_title(w: &WindowInfo) -> &str {
    if !w.title.is_empty() {
        &w.title
    } else if !w.app_id.is_empty() {
        &w.app_id
    } else {
        "Cửa sổ"
    }
}

struct Painter<'a> {
    c: &'a mut Canvas,
    scale: f32,
}

impl Painter<'_> {
    fn measure(&self, r: &mut Renderer, s: &str, size: f32) -> f32 {
        r.measure(s, size * self.scale) / self.scale
    }

    /// Vẽ chữ căn giữa theo chiều dọc của bar, trả về bề rộng (pixel logic).
    fn text(&mut self, r: &mut Renderer, s: &str, size: f32, x: f32, color: Rgb) -> f32 {
        let px = size * self.scale;
        let lm = r.font().line_metrics(px);
        let center = (HEIGHT as f32 - 1.0) / 2.0 * self.scale;
        let baseline = (center + (lm.ascent - lm.descent) / 2.0).round();
        self.c.draw_text_with(r, s, px, (x * self.scale).round(), baseline, color) / self.scale
    }

    fn pill(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgb) {
        let s = self.scale;
        self.c.fill_round_rect(x * s, y * s, w * s, h * s, radius * s, color);
    }
}

/// Cắt bớt chữ cho vừa `max` (pixel logic), thêm dấu "…".
fn truncate(p: &Painter, r: &mut Renderer, text: &str, size: f32, max: f32) -> String {
    if p.measure(r, text, size) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if p.measure(r, &candidate, size) <= max {
            return candidate;
        }
    }
    "…".to_string()
}

/// Vẽ thanh bar rộng `width` pixel logic ở tỉ lệ `scale`. Trả về ảnh và các vùng bấm được.
pub fn draw(fonts: &mut Fonts, f: &Frame, width: u32, scale: f32) -> (Canvas, Vec<Region>) {
    let w_px = (width as f32 * scale).round() as u32;
    let h_px = (HEIGHT as f32 * scale).round() as u32;
    let mut canvas = Canvas::new(w_px, h_px, PAGE);
    let line = scale.round().max(1.0) as u32;
    canvas.fill_rect(0, (h_px - line) as i32, w_px, line, LINE);
    let mut p = Painter { c: &mut canvas, scale };
    let Fonts { regular, bold } = fonts;
    let mut regions = Vec::new();

    // Nút Desktop 1, 2, 3.
    let mut x = 8.0;
    for d in [1u8, 2, 3] {
        let active = f.state.desk == d;
        let hovered = f.hover == Some(Hit::Desk(d));
        let icon = match d {
            1 => ICON_FULL,
            2 => ICON_SPLIT,
            _ => ICON_FLOAT,
        };
        let label = d.to_string();
        let count = f.state.count(d).to_string();
        let w = 9.0 + p.measure(regular, icon, 12.0) + 6.0 + p.measure(bold, &label, 12.0) + 6.0
            + p.measure(regular, &count, 10.0)
            + 9.0;
        let (bg, fg) = match (active, hovered) {
            (true, _) => (Some(ACCENT), ON_ACCENT),
            (false, true) => (Some(HOVER), FG),
            (false, false) => (None, MUTED),
        };
        if let Some(bg) = bg {
            p.pill(x, PILL_Y, w, PILL_H, 5.0, bg);
        }
        let mut tx = x + 9.0;
        tx += p.text(regular, icon, 12.0, tx, fg) + 6.0;
        tx += p.text(bold, &label, 12.0, tx, fg) + 6.0;
        p.text(regular, &count, 10.0, tx, fg);
        regions.push(Region { x0: x, x1: x + w, hit: Hit::Desk(d) });
        x += w + 3.0;
    }
    x += 7.0;

    // Bên phải: đồng hồ, nút khoá màn hình, nút mở terminal.
    let clock_w = p.measure(regular, f.clock, 12.0);
    let clock_x = width as f32 - 12.0 - clock_w;
    p.text(regular, f.clock, 12.0, clock_x, MUTED);
    let lock_w = 26.0;
    let lock_x = clock_x - 8.0 - lock_w;
    let lock_hover = f.hover == Some(Hit::Lock);
    if lock_hover {
        p.pill(lock_x, PILL_Y, lock_w, PILL_H, 5.0, HOVER);
    }
    let lock_text_w = p.measure(regular, ICON_LOCK, 12.0);
    p.text(regular, ICON_LOCK, 12.0, lock_x + (lock_w - lock_text_w) / 2.0, if lock_hover { FG } else { MUTED });
    regions.push(Region { x0: lock_x, x1: lock_x + lock_w, hit: Hit::Lock });
    let plus_w = 26.0;
    let plus_x = lock_x - 2.0 - plus_w;
    if f.hover == Some(Hit::Terminal) {
        p.pill(plus_x, PILL_Y, plus_w, PILL_H, 5.0, HOVER);
    }
    let plus_text_w = p.measure(regular, "+", 16.0);
    p.text(regular, "+", 16.0, plus_x + (plus_w - plus_text_w) / 2.0, FG);
    regions.push(Region { x0: plus_x, x1: plus_x + plus_w, hit: Hit::Terminal });
    let tabs_end = plus_x - 10.0;

    // Tab các cửa sổ của desktop đang xem.
    for win in f.state.current() {
        let on = f.state.focused == Some(win.id);
        let hovered = matches!(f.hover, Some(Hit::Tab(id)) | Some(Hit::Close(id)) if id == win.id);
        let (glyph, glyph_color) = app_glyph(&win.app_id);
        let glyph_color = if win.minimized { DIM } else { glyph_color };
        let title = truncate(&p, regular, display_title(win), 12.0, TITLE_MAX);
        let glyph_w = p.measure(regular, glyph, 13.0);
        let title_w = p.measure(regular, &title, 12.0);
        let close_w = p.measure(regular, ICON_CLOSE, 10.0);
        let w = 9.0 + glyph_w + 7.0 + title_w + 9.0 + close_w + 7.0;
        if x + w > tabs_end {
            break; // hết chỗ trên thanh bar
        }
        match (on, hovered) {
            (true, _) => p.pill(x, PILL_Y, w, PILL_H, 5.0, RAISE),
            (false, true) => p.pill(x, PILL_Y, w, PILL_H, 5.0, HOVER),
            _ => {}
        }
        if on {
            p.pill(x + 6.0, PILL_Y + PILL_H - 2.0, w - 12.0, 2.0, 1.0, ACCENT);
        }
        let mut tx = x + 9.0;
        tx += p.text(regular, glyph, 13.0, tx, glyph_color) + 7.0;
        let title_color = match (on || hovered, win.minimized) {
            (true, _) => FG,
            (false, true) => DIM,
            (false, false) => MUTED,
        };
        tx += p.text(regular, &title, 12.0, tx, title_color) + 9.0;
        let close_hover = f.hover == Some(Hit::Close(win.id));
        p.text(regular, ICON_CLOSE, 10.0, tx, if close_hover { FG } else { MUTED });
        // Vùng nút đóng đứng trước để được bắt trước vùng tab.
        regions.push(Region { x0: tx - 4.0, x1: tx + close_w + 4.0, hit: Hit::Close(win.id) });
        regions.push(Region { x0: x, x1: x + w, hit: Hit::Tab(win.id) });
        x += w + 2.0;
    }

    (canvas, regions)
}

/// Trạng thái mẫu cho bản xem trước.
pub fn sample_state() -> State {
    let w = |id, title: &str, app_id: &str, desk| WindowInfo { id, title: title.into(), app_id: app_id.into(), desk, minimized: false };
    State {
        desk: 2,
        windows: vec![
            w(1, "Wayland – ArchWiki — Mozilla Firefox", "firefox", 1),
            w(2, "Ý tưởng desktop.md", "org.gnome.TextEditor", 1),
            w(3, "layout.rs — linux_distro", "code", 2),
            w(4, "~/dev/shell", "foot", 2),
            w(5, "Tệp", "org.gnome.Nautilus", 2),
            w(6, "Wayland – ArchWiki — Mozilla Firefox", "firefox", 3),
            WindowInfo { minimized: true, ..w(7, "Nhạc", "spotify", 3) },
            w(8, "~", "foot", 3),
        ],
        focused: Some(4),
    }
}
