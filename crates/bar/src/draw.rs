//! Vẽ thanh bar lên một ảnh bằng CPU. Dùng chung cho bản chạy thật (layer-shell) và bản xem
//! trước PNG. Toạ độ trong file này tính bằng pixel logic, nhân `scale` khi vẽ.

use ipc::{State, WindowInfo};

use crate::panel::{self, I_BT, I_WIFI_OFF};
use crate::system::System;
use crate::traymodel::{self, Status, TrayItem};
use textrender::{Canvas, Font, Renderer, Rgb, Settings};

/// Chiều cao thanh bar, kể cả đường kẻ 1 px bên dưới. Cũng là vùng bar giữ riêng trên màn hình.
pub const HEIGHT: u32 = 34;

// Bảng màu Materia Manjaro, giống shell.
pub(crate) const PAGE: Rgb = [0x1d, 0x1d, 0x1d];
pub(crate) const RAISE: Rgb = [0x30, 0x30, 0x30];
pub(crate) const HOVER: Rgb = [0x38, 0x38, 0x38];
pub(crate) const LINE: Rgb = [0x3a, 0x3a, 0x3a];
pub(crate) const FG: Rgb = [0xed, 0xf0, 0xf5];
pub(crate) const MUTED: Rgb = [0xa0, 0xaa, 0xab];
pub(crate) const ACCENT: Rgb = [0x41, 0xc7, 0x7c];
pub(crate) const ON_ACCENT: Rgb = PAGE;
pub(crate) const YELLOW: Rgb = [0xf9, 0xa5, 0x5b];
pub(crate) const RED: Rgb = [0xe6, 0x4e, 0x42];
/// Chữ của tab cửa sổ đang thu nhỏ.
pub(crate) const DIM: Rgb = [0x6a, 0x72, 0x73];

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
    /// Nút `+`: mở menu ứng dụng.
    Apps,
    Lock,
    /// Nhóm biểu tượng trạng thái hoặc đồng hồ: mở / đóng trung tâm điều khiển.
    Controls,
    /// Biểu tượng của một app trong khay (chỉ số trong danh sách khay).
    Tray(usize),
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
    pub(crate) regular: Renderer,
    pub(crate) bold: Renderer,
}

impl Fonts {
    /// RobotoMono Nerd Font Propo (có biểu tượng), không có thì một font đơn cách thường gặp.
    /// Chữ: Google Sans (thường 400, đậm 700), biểu tượng lấy từ RobotoMono Nerd Font Propo. Máy
    /// chưa có Google Sans thì dùng RobotoMono Nerd Font Propo cho cả hai như trước.
    pub fn load() -> Option<Self> {
        let s = Settings::RECOMMENDED;
        if let Some(ui) = textrender::UiFonts::find() {
            return Some(Self { regular: ui.renderer(400.0, s), bold: ui.renderer(700.0, s) });
        }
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
    pub system: &'a System,
    /// Trung tâm điều khiển đang mở (nhóm biểu tượng được tô nền).
    pub panel_open: bool,
    /// App trong khay ứng dụng chạy nền.
    pub tray: &'a [TrayItem],
    /// Tên app theo mã (từ file .desktop), cho chữ trên tab cửa sổ.
    pub names: &'a std::collections::HashMap<String, String>,
    /// Biểu tượng app theo app_id của cửa sổ (`IconFinder::load_app_icon`), đã đọc ở cỡ
    /// `TAB_ICON` × tỉ lệ. Thiếu thì tab vẽ chữ cái đầu của tên app.
    pub tab_icons: &'a std::collections::HashMap<String, Option<traymodel::Icon>>,
}

/// Cỡ biểu tượng app trên tab cửa sổ (pixel logic).
pub const TAB_ICON: f32 = 16.0;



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

    // Bên phải: nhóm biểu tượng trạng thái + đồng hồ (mở trung tâm điều khiển), nút khoá màn
    // hình, nút mở terminal.
    let sys = f.system;
    let mut icons: Vec<(&str, Rgb, Option<String>)> = Vec::new();
    if let Some(w) = &sys.wifi {
        match (w.enabled, w.active()) {
            (false, _) => icons.push((I_WIFI_OFF, DIM, None)),
            (true, Some(n)) => icons.push((panel::wifi_icon(n.signal), FG, None)),
            (true, None) => icons.push((panel::wifi_icon(0), DIM, None)),
        }
    }
    if let Some(bt) = &sys.bluetooth {
        if bt.powered {
            let color = if bt.connected().next().is_some() { ACCENT } else { FG };
            icons.push((I_BT, color, None));
        }
    }
    if let Some(a) = sys.audio {
        icons.push((panel::volume_icon(a.volume, a.muted), if a.muted { DIM } else { FG }, None));
    }
    if let Some(bat) = sys.battery {
        let color = if bat.percent <= 15 && !bat.charging { RED } else if bat.charging { ACCENT } else { FG };
        icons.push((panel::battery_icon(bat.percent), color, Some(format!("{}%", bat.percent))));
    }
    let clock_w = p.measure(regular, f.clock, 12.0);
    let icons_w: f32 = icons
        .iter()
        .map(|(i, _, label)| {
            p.measure(regular, i, 13.0) + label.as_ref().map_or(0.0, |l| 4.0 + p.measure(regular, l, 11.0)) + 10.0
        })
        .sum();
    let group_w = 10.0 + icons_w + clock_w + 10.0;
    let group_x = width as f32 - 6.0 - group_w;
    let group_hover = f.hover == Some(Hit::Controls);
    if f.panel_open {
        p.pill(group_x, PILL_Y, group_w, PILL_H, 5.0, RAISE);
    } else if group_hover {
        p.pill(group_x, PILL_Y, group_w, PILL_H, 5.0, HOVER);
    }
    let mut ix = group_x + 10.0;
    for (icon, color, label) in &icons {
        ix += p.text(regular, icon, 13.0, ix, *color);
        if let Some(l) = label {
            ix += 4.0 + p.text(regular, l, 11.0, ix + 4.0, MUTED);
        }
        ix += 10.0;
    }
    let clock_x = ix;
    p.text(regular, f.clock, 12.0, clock_x, if f.panel_open || group_hover { FG } else { MUTED });
    regions.push(Region { x0: group_x, x1: group_x + group_w, hit: Hit::Controls });
    let lock_w = 26.0;
    let lock_x = group_x - 4.0 - lock_w;
    let lock_hover = f.hover == Some(Hit::Lock);
    if lock_hover {
        p.pill(lock_x, PILL_Y, lock_w, PILL_H, 5.0, HOVER);
    }
    let lock_text_w = p.measure(regular, ICON_LOCK, 12.0);
    p.text(regular, ICON_LOCK, 12.0, lock_x + (lock_w - lock_text_w) / 2.0, if lock_hover { FG } else { MUTED });
    regions.push(Region { x0: lock_x, x1: lock_x + lock_w, hit: Hit::Lock });
    let plus_w = 26.0;
    let plus_x = lock_x - 2.0 - plus_w;
    if f.hover == Some(Hit::Apps) {
        p.pill(plus_x, PILL_Y, plus_w, PILL_H, 5.0, HOVER);
    }
    let plus_text_w = p.measure(regular, "+", 16.0);
    p.text(regular, "+", 16.0, plus_x + (plus_w - plus_text_w) / 2.0, FG);
    regions.push(Region { x0: plus_x, x1: plus_x + plus_w, hit: Hit::Apps });

    // Khay ứng dụng chạy nền: app đang hoạt động (app chỉ chạy nền im lặng thì xem trong bảng).
    let mut tx_end = plus_x - 6.0;
    let slot = 26.0;
    for (i, item) in f.tray.iter().enumerate().rev() {
        if item.status == Status::Passive {
            continue;
        }
        let x = tx_end - slot;
        if f.hover == Some(Hit::Tray(i)) {
            p.pill(x, PILL_Y, slot, PILL_H, 5.0, HOVER);
        }
        let s = p.scale;
        let size = (16.0 * s).round() as u32;
        let ix = ((x + (slot - 16.0) / 2.0) * s).round() as i32;
        let iy = (((HEIGHT as f32 - 1.0) / 2.0 - 8.0) * s).round() as i32;
        match &item.icon {
            Some(icon) => traymodel::draw_icon(p.c, icon, ix, iy, size),
            None => {
                let letter: String = item.name().chars().next().unwrap_or('?').to_uppercase().collect();
                let lw = p.measure(regular, &letter, 11.0);
                p.pill(x + (slot - 16.0) / 2.0, PILL_Y + 4.0, 16.0, 16.0, 4.0, RAISE);
                p.text(regular, &letter, 11.0, x + (slot - lw) / 2.0, FG);
            }
        }
        if item.status == Status::NeedsAttention {
            p.pill(x + slot - 9.0, PILL_Y + 3.0, 5.0, 5.0, 2.5, ACCENT);
        }
        regions.push(Region { x0: x, x1: x + slot, hit: Hit::Tray(i) });
        tx_end = x;
    }
    let tabs_end = tx_end - 10.0;

    // Tab các cửa sổ của desktop đang xem.
    for win in f.state.current() {
        let on = f.state.focused == Some(win.id);
        let hovered = matches!(f.hover, Some(Hit::Tab(id)) | Some(Hit::Close(id)) if id == win.id);
        // Tab chỉ ghi tên app và PID (tiêu đề cửa sổ hay dài và đổi liên tục: tên thư mục, trang web…).
        let name = crate::desktop::app_display_name(&win.app_id, f.names);
        let title = truncate(&p, regular, &name, 12.0, TITLE_MAX);
        let pid = win.pid.map(|p| p.to_string()).unwrap_or_default();
        let title_w = p.measure(regular, &title, 12.0);
        let pid_w = if pid.is_empty() { 0.0 } else { 5.0 + p.measure(regular, &pid, 10.0) };
        let close_w = p.measure(regular, ICON_CLOSE, 10.0);
        let w = 9.0 + TAB_ICON + 7.0 + title_w + pid_w + 9.0 + close_w + 7.0;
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
        // Biểu tượng của app (cửa sổ thu nhỏ thì mờ đi); không có thì chữ cái đầu của tên app.
        let (s, size) = (p.scale, (TAB_ICON * p.scale).round() as u32);
        let iy = (((HEIGHT as f32 - 1.0) / 2.0 - TAB_ICON / 2.0) * s).round() as i32;
        match f.tab_icons.get(&win.app_id).and_then(Option::as_ref) {
            Some(icon) => {
                let opacity = if win.minimized { 0.45 } else { 1.0 };
                traymodel::draw_icon_faded(p.c, icon, (tx * s).round() as i32, iy, size, opacity);
            }
            None => {
                let letter: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
                let lw = p.measure(regular, &letter, 11.0);
                p.pill(tx, PILL_Y + 4.0, TAB_ICON, TAB_ICON, 4.0, RAISE);
                p.text(regular, &letter, 11.0, tx + (TAB_ICON - lw) / 2.0, if win.minimized { DIM } else { FG });
            }
        }
        tx += TAB_ICON + 7.0;
        let title_color = match (on || hovered, win.minimized) {
            (true, _) => FG,
            (false, true) => DIM,
            (false, false) => MUTED,
        };
        tx += p.text(regular, &title, 12.0, tx, title_color);
        if !pid.is_empty() {
            tx += 5.0 + p.text(regular, &pid, 10.0, tx + 5.0, DIM);
        }
        tx += 9.0;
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
    let w = |id, title: &str, app_id: &str, desk| WindowInfo {
        id,
        title: title.into(),
        app_id: app_id.into(),
        desk,
        minimized: false,
        pid: Some(1200 + id as u32 * 37),
    };
    State {
        desk: 2,
        windows: vec![
            w(1, "Wayland – ArchWiki — Mozilla Firefox", "firefox", 1),
            w(2, "desktop-ideas.md", "org.gnome.TextEditor", 1),
            w(3, "layout.rs — linux_distro", "code", 2),
            w(4, "~/dev/shell", "foot", 2),
            w(5, "Files", "org.gnome.Nautilus", 2),
            w(6, "Wayland – ArchWiki — Mozilla Firefox", "firefox", 3),
            WindowInfo { minimized: true, ..w(7, "Music", "spotify", 3) },
            w(8, "~", "foot", 3),
        ],
        focused: Some(4),
    }
}
