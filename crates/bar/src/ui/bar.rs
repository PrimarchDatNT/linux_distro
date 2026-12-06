//! Vẽ thanh bar lên một ảnh bằng CPU. Dùng chung cho bản chạy thật (layer-shell) và bản xem
//! trước PNG. Toạ độ trong file này tính bằng pixel logic, nhân `scale` khi vẽ.

use ipc::{State, WindowInfo};

use textrender::{Canvas, Renderer, Rgb};
use ui_kit::palette::{accent, CONTROL, DIM, FG, HOVER, LINE, MUTED, on_accent, PAGE, RAISE, RED};
use ui_kit::{Icon, Painter};

use crate::model::startup::DOTS;
use crate::model::system::System;
use crate::model::tray::{Status, TrayItem};
use crate::ui::glyphs::{I_BT, I_CLIP, I_LOCK, I_WIFI, I_WIFI_OFF, battery_icon, volume_icon, wifi_icon, wifi_partial};
use ui_kit::lucide;

/// Chiều cao thanh bar, kể cả đường kẻ 1 px bên dưới. Cũng là vùng bar giữ riêng trên màn hình.
pub const HEIGHT: u32 = 34;

/// Biểu tượng kiểu xếp cửa sổ của desktop 1 (một cửa sổ đầy màn hình), 2 (chia cột), 3 (cửa sổ nổi).
const ICON_FULL: &str = lucide::APP_WINDOW;
const ICON_SPLIT: &str = lucide::COLUMNS_2;
const ICON_FLOAT: &str = lucide::COPY;
/// Cỡ biểu tượng trên nút desktop, và lề hai bên biểu tượng.
const DESK_ICON: f32 = 13.0;
const DESK_PAD: f32 = 10.0;
const ICON_CLOSE: &str = lucide::X;

const PILL_H: f32 = 24.0;
const PILL_Y: f32 = (HEIGHT as f32 - 1.0 - PILL_H) / 2.0;
const TITLE_MAX: f32 = 150.0;
/// Tên app trên tab rút gọn tới chừng này thì thôi, chuyển sang tab chỉ có biểu tượng.
const TITLE_MIN: f32 = 44.0;
/// Khoảng cách giữa hai tab.
const TAB_GAP: f32 = 2.0;
/// Tab chỉ có biểu tượng, và nút `‹ N` / `N ›` ở hai đầu dải tab khi phải cuộn.
const ICON_TAB_W: f32 = 9.0 + TAB_ICON + 9.0;
const CHIP_W: f32 = 40.0;

/// Chỗ bấm trên thanh bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Desk(u8),
    Tab(u64),
    Close(u64),
    /// Nút `+`: mở menu ứng dụng.
    Apps,
    /// Nút clipboard cạnh `+` (như biểu tượng Klipper của KDE): mở / đóng lịch sử clipboard.
    Clipboard,
    Lock,
    /// Nhóm biểu tượng trạng thái hoặc đồng hồ: mở / đóng trung tâm điều khiển.
    Controls,
    /// Biểu tượng của một app trong khay (chỉ số trong danh sách khay).
    Tray(usize),
    /// Nút `‹ N` / `N ›` ở hai đầu dải tab khi không đủ chỗ: bấm trái để cuộn một trang, bấm phải
    /// để mở danh sách mọi cửa sổ.
    TabsBack,
    TabsForward,
}

/// Bề rộng các phần của một tab đủ (pixel logic): tên app (đã cắt ở [`TITLE_MAX`]), PID, nút đóng.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabSize {
    pub title: f32,
    pub pid: f32,
    pub close: f32,
}

/// Tab vẽ thế nào khi không đủ chỗ (như thanh tác vụ của KDE, thanh tab của Firefox): đủ; bỏ PID và
/// rút tên app đều nhau; chỉ biểu tượng; chỉ biểu tượng và cuộn được, hai đầu có nút ghi số tab ẩn.
/// Tab của cửa sổ đang chọn luôn vẽ đủ (biểu tượng, tên app, PID, nút đóng), như tab của Chrome.
#[derive(Clone, Debug, PartialEq)]
pub enum TabLayout {
    Full,
    /// Tên app tối đa chừng này (pixel logic), không có PID.
    Shrunk(f32),
    IconsOnly,
    /// Hiện `count` tab (chỉ biểu tượng) bắt đầu từ tab thứ `first`; `first` tab ẩn bên trái, còn lại
    /// ẩn bên phải.
    Scroll { first: usize, count: usize },
}

fn full_w(t: &TabSize) -> f32 {
    9.0 + TAB_ICON + 7.0 + t.title + t.pid + 9.0 + t.close + 7.0
}

fn shrunk_w(t: &TabSize, max_title: f32) -> f32 {
    9.0 + TAB_ICON + 7.0 + t.title.min(max_title) + 9.0 + t.close + 7.0
}

fn total(widths: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = widths.fold((0.0, 0), |(s, n), w| (s + w, n + 1));
    sum + TAB_GAP * (n as f32 - 1.0).max(0.0)
}

/// Chọn cách vẽ các tab `tabs` trong `avail` pixel logic; `focused`: vị trí tab của cửa sổ đang chọn
/// (luôn vẽ đủ). Khi phải cuộn: `scroll` là tab đầu muốn hiện (lăn chuột, bấm nút đổi nó), `reveal`:
/// đưa tab đang chọn vào tầm nhìn (cửa sổ vừa đổi).
pub fn tab_layout(avail: f32, tabs: &[TabSize], focused: Option<usize>, scroll: usize, reveal: bool) -> TabLayout {
    let focused = focused.filter(|f| *f < tabs.len());
    // Bề rộng mọi tab khi tab đang chọn vẽ đủ, các tab khác vẽ theo `other`.
    let width = |other: &dyn Fn(&TabSize) -> f32| total(tabs.iter().enumerate().map(|(i, t)| if Some(i) == focused { full_w(t) } else { other(t) }));
    if total(tabs.iter().map(full_w)) <= avail {
        return TabLayout::Full;
    }
    if width(&|t| shrunk_w(t, TITLE_MIN)) <= avail {
        // Tên dài nhất vừa chỗ: tìm nhị phân giữa TITLE_MIN và TITLE_MAX.
        let (mut lo, mut hi) = (TITLE_MIN, TITLE_MAX);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if width(&|t| shrunk_w(t, mid)) <= avail { lo = mid } else { hi = mid }
        }
        return TabLayout::Shrunk(lo.floor());
    }
    if width(&|_| ICON_TAB_W) <= avail {
        return TabLayout::IconsOnly;
    }
    // Hai nút ở hai đầu luôn chiếm chỗ (tab không xô lệch khi một bên hết tab ẩn); tab đang chọn
    // chiếm chỗ của một tab đủ.
    let room = avail - 2.0 * (CHIP_W + TAB_GAP);
    let extra = focused.map_or(0.0, |f| full_w(&tabs[f]) - ICON_TAB_W);
    let count = ((room - extra) / (ICON_TAB_W + TAB_GAP)).floor().max(1.0) as usize;
    let count = count.min(tabs.len());
    let mut first = scroll.min(tabs.len() - count);
    if let Some(r) = focused.filter(|_| reveal) {
        if r < first {
            first = r;
        } else if r >= first + count {
            first = r + 1 - count;
        }
    }
    TabLayout::Scroll { first, count }
}

/// Một vùng bấm được, theo chiều ngang (bar cao một hàng nên không cần chiều dọc).
pub type Region = ui_kit::Region<Hit>;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn hit_test(regions: &[Region], x: f32) -> Option<Hit> {
    ui_kit::hit_test(regions, x, 0.0)
}

pub struct Fonts {
    pub(crate) regular: Renderer,
    pub(crate) bold: Renderer,
}

impl Fonts {
    /// Chữ: font chung đã chọn trong KDE (thường đúng độ đậm đã chọn, ví dụ Medium; đậm 700), chưa
    /// chọn thì Google Sans (thường 400, đậm 700); biểu tượng lấy từ font Lucide (thiếu biểu tượng
    /// nào thì lấy từ RobotoMono Nerd Font Propo). Máy không có cả hai font chữ thì dùng RobotoMono
    /// Nerd Font Propo, không có nữa thì một font đơn cách thường gặp.
    pub fn load() -> Option<Self> {
        let pair = ui_kit::fonts::load_pair((400.0, 700.0), ui_kit::fonts::NERD_BOLD)?;
        Some(Self { regular: pair.first, bold: pair.second })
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
    /// Nút clipboard: `None` khi bar không đọc được clipboard (compositor không có ext-data-control),
    /// `Some(true)` khi lịch sử clipboard đang mở.
    pub clipboard: Option<bool>,
    /// Tên app theo mã (từ file .desktop), cho chữ trên tab cửa sổ.
    pub names: &'a std::collections::HashMap<String, String>,
    /// Biểu tượng app theo app_id của cửa sổ (`IconFinder::load_app_icon`), đã đọc ở cỡ
    /// `TAB_ICON` × tỉ lệ. Thiếu thì tab vẽ chữ cái đầu của tên app.
    pub tab_icons: &'a std::collections::HashMap<String, Option<Icon>>,
    /// Khi phải cuộn dải tab: tab đầu muốn hiện, và có cần đưa tab của cửa sổ đang chọn vào tầm nhìn
    /// không (cửa sổ vừa đổi).
    pub tab_scroll: usize,
    pub reveal_focused: bool,
    /// Lúc vừa vào phiên: khung của spinner chờ các phần của bar đọc xong (các chấm braille đang
    /// sáng, `model::startup`); `None` khi đã xong.
    pub startup: Option<u8>,
}

/// Cỡ biểu tượng app trên tab cửa sổ (pixel logic).
pub const TAB_ICON: f32 = 16.0;



/// Chữ nằm giữa theo chiều dọc của thanh bar (đường chân chữ làm tròn theo pixel thật để mọi chữ
/// trên bar thẳng hàng); trả về bề rộng (pixel logic).
fn text(p: &mut Painter, r: &mut Renderer, s: &str, size: f32, x: f32, color: Rgb) -> f32 {
    let center = (HEIGHT as f32 - 1.0) / 2.0 * p.scale;
    p.text_in_row(r, s, size, x, center, color)
}

/// Vẽ thanh bar rộng `width` pixel logic ở tỉ lệ `scale`. Trả về ảnh, các vùng bấm được, và cách đã
/// vẽ dải tab (để nhớ chỗ đang cuộn).
pub fn draw(fonts: &mut Fonts, f: &Frame, width: u32, scale: f32) -> (Canvas, Vec<Region>, TabLayout) {
    let w_px = (width as f32 * scale).round() as u32;
    let h_px = (HEIGHT as f32 * scale).round() as u32;
    let mut canvas = Canvas::new(w_px, h_px, PAGE);
    let line = scale.round().max(1.0) as u32;
    canvas.fill_rect(0, (h_px - line) as i32, w_px, line, LINE);
    let mut p = Painter::new(&mut canvas, scale);
    let Fonts { regular, .. } = fonts;
    let mut regions = Vec::new();

    // Nút Desktop 1, 2, 3: chỉ biểu tượng kiểu xếp cửa sổ (tab, chia ô, tự do).
    let mut x = 8.0;
    for d in [1u8, 2, 3] {
        let active = f.state.desk == d;
        let hovered = f.hover == Some(Hit::Desk(d));
        let icon = match d {
            1 => ICON_FULL,
            2 => ICON_SPLIT,
            _ => ICON_FLOAT,
        };
        let icon_w = p.measure(regular, icon, DESK_ICON);
        let w = (icon_w + 2.0 * DESK_PAD).max(PILL_H);
        let (bg, fg) = match (active, hovered) {
            (true, _) => (Some(accent()), on_accent()),
            (false, true) => (Some(HOVER), FG),
            (false, false) => (None, MUTED),
        };
        if let Some(bg) = bg {
            p.round_rect(x, PILL_Y, w, PILL_H, 5.0, bg);
        }
        text(&mut p, regular, icon, DESK_ICON, x + (w - icon_w) / 2.0, fg);
        regions.push(Region::span(x, x + w, Hit::Desk(d)));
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
            (true, Some(n)) => icons.push((wifi_icon(n.signal), FG, None)),
            (true, None) => icons.push((wifi_icon(0), DIM, None)),
        }
    }
    if let Some(bt) = &sys.bluetooth {
        if bt.powered {
            let color = if bt.connected().next().is_some() { accent() } else { FG };
            icons.push((I_BT, color, None));
        }
    }
    if let Some(a) = sys.audio {
        icons.push((volume_icon(a.volume, a.muted), if a.muted { DIM } else { FG }, None));
    }
    if let Some(bat) = sys.battery {
        let color = if bat.percent <= 15 && !bat.charging { RED } else if bat.charging { accent() } else { FG };
        icons.push((battery_icon(bat.percent), color, Some(format!("{}%", bat.percent))));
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
        p.round_rect(group_x, PILL_Y, group_w, PILL_H, 5.0, RAISE);
    } else if group_hover {
        p.round_rect(group_x, PILL_Y, group_w, PILL_H, 5.0, HOVER);
    }
    let mut ix = group_x + 10.0;
    for (icon, color, label) in &icons {
        if wifi_partial(icon) {
            text(&mut p, regular, I_WIFI, 13.0, ix, CONTROL);
        }
        ix += text(&mut p, regular, icon, 13.0, ix, *color);
        if let Some(l) = label {
            ix += 4.0 + text(&mut p, regular, l, 11.0, ix + 4.0, MUTED);
        }
        ix += 10.0;
    }
    let clock_x = ix;
    text(&mut p, regular, f.clock, 12.0, clock_x, if f.panel_open || group_hover { FG } else { MUTED });
    regions.push(Region::span(group_x, group_x + group_w, Hit::Controls));
    let lock_w = 26.0;
    let lock_x = group_x - 4.0 - lock_w;
    let lock_hover = f.hover == Some(Hit::Lock);
    if lock_hover {
        p.round_rect(lock_x, PILL_Y, lock_w, PILL_H, 5.0, HOVER);
    }
    let lock_text_w = p.measure(regular, I_LOCK, 12.0);
    text(&mut p, regular, I_LOCK, 12.0, lock_x + (lock_w - lock_text_w) / 2.0, if lock_hover { FG } else { MUTED });
    regions.push(Region::span(lock_x, lock_x + lock_w, Hit::Lock));
    let plus_w = 26.0;
    let plus_x = lock_x - 2.0 - plus_w;
    if f.hover == Some(Hit::Apps) {
        p.round_rect(plus_x, PILL_Y, plus_w, PILL_H, 5.0, HOVER);
    }
    let plus_text_w = p.measure(regular, "+", 16.0);
    text(&mut p, regular, "+", 16.0, plus_x + (plus_w - plus_text_w) / 2.0, FG);
    regions.push(Region::span(plus_x, plus_x + plus_w, Hit::Apps));

    // Nút clipboard (lịch sử clipboard, như Klipper của KDE), bên trái nút `+`.
    let mut tx_end = plus_x - 6.0;
    if let Some(open) = f.clipboard {
        let clip_w = 26.0;
        let clip_x = plus_x - 2.0 - clip_w;
        let hover = f.hover == Some(Hit::Clipboard);
        if open {
            p.round_rect(clip_x, PILL_Y, clip_w, PILL_H, 5.0, RAISE);
        } else if hover {
            p.round_rect(clip_x, PILL_Y, clip_w, PILL_H, 5.0, HOVER);
        }
        let clip_text_w = p.measure(regular, I_CLIP, 13.0);
        text(&mut p, regular, I_CLIP, 13.0, clip_x + (clip_w - clip_text_w) / 2.0, if open || hover { FG } else { MUTED });
        regions.push(Region::span(clip_x, clip_x + clip_w, Hit::Clipboard));
        tx_end = clip_x - 6.0;
    }

    // Khay ứng dụng chạy nền: app đang hoạt động (app chỉ chạy nền im lặng thì xem trong bảng).
    let slot = 26.0;
    for (i, item) in f.tray.iter().enumerate().rev() {
        if item.status == Status::Passive {
            continue;
        }
        let x = tx_end - slot;
        if f.hover == Some(Hit::Tray(i)) {
            p.round_rect(x, PILL_Y, slot, PILL_H, 5.0, HOVER);
        }
        match &item.icon {
            Some(icon) => p.icon(icon, x + (slot - 16.0) / 2.0, (HEIGHT as f32 - 1.0) / 2.0 - 8.0, 16.0),
            None => {
                let letter: String = item.name().chars().next().unwrap_or('?').to_uppercase().collect();
                let lw = p.measure(regular, &letter, 11.0);
                p.round_rect(x + (slot - 16.0) / 2.0, PILL_Y + 4.0, 16.0, 16.0, 4.0, RAISE);
                text(&mut p, regular, &letter, 11.0, x + (slot - lw) / 2.0, FG);
            }
        }
        if item.status == Status::NeedsAttention {
            p.round_rect(x + slot - 9.0, PILL_Y + 3.0, 5.0, 5.0, 2.5, accent());
        }
        regions.push(Region::span(x, x + slot, Hit::Tray(i)));
        tx_end = x;
    }
    // Spinner chờ các phần của bar đọc xong, lúc vừa vào phiên: chữ braille của spinner `dots` (ora),
    // vẽ từng chấm (lưới 2×3, toạ độ nguyên để chấm sắc nét).
    if let Some(bits) = f.startup {
        let (dot, gap) = (3.0, 2.0);
        let (w, h) = (2.0 * dot + gap, 3.0 * dot + 2.0 * gap);
        let x0 = (tx_end - 8.0 - w).round();
        let y0 = ((HEIGHT as f32 - 1.0 - h) / 2.0).round();
        let lit = DOTS.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0);
        for (_, &(col, row)) in lit {
            let (x, y) = (x0 + col as f32 * (dot + gap), y0 + row as f32 * (dot + gap));
            p.round_rect(x, y, dot, dot, dot / 2.0, accent());
        }
        tx_end = x0 - 4.0;
    }
    let tabs_end = tx_end - 10.0;

    // Tab các cửa sổ của desktop đang xem; không đủ chỗ thì rút gọn (`tab_layout`).
    let wins: Vec<&WindowInfo> = f.state.current().collect();
    let names: Vec<String> = wins.iter().map(|w| crate::model::apps::app_display_name(&w.app_id, f.names)).collect();
    let close_w = p.measure(regular, ICON_CLOSE, 11.0);
    let sizes: Vec<TabSize> = wins
        .iter()
        .zip(&names)
        .map(|(w, name)| {
            let title = p.fit(regular, name, 12.0, TITLE_MAX);
            TabSize {
                title: p.measure(regular, &title, 12.0),
                pid: w.pid.map_or(0.0, |pid| 5.0 + p.measure(regular, &pid.to_string(), 10.0)),
                close: close_w,
            }
        })
        .collect();
    let focused = wins.iter().position(|w| f.state.focused == Some(w.id));
    let layout = tab_layout(tabs_end - x, &sizes, focused, f.tab_scroll, f.reveal_focused);
    let order: Vec<usize> = match layout {
        TabLayout::Scroll { first, count } => (first..first + count).collect(),
        _ => (0..wins.len()).collect(),
    };
    // Dải tab cuộn được: nút `‹ N` bên trái (N tab ẩn bên trái).
    if let TabLayout::Scroll { first, .. } = layout {
        let w = chip(&mut p, regular, f, x, Hit::TabsBack, first);
        regions.push(Region::span(x, x + w, Hit::TabsBack));
        x += w + TAB_GAP;
    }
    for i in order {
        let (win, name) = (wins[i], &names[i]);
        let on = f.state.focused == Some(win.id);
        let hovered = matches!(f.hover, Some(Hit::Tab(id)) | Some(Hit::Close(id)) if id == win.id);
        // Tab đang chọn luôn vẽ đủ; các tab khác theo cách thu gọn đã chọn.
        let standard = matches!(layout, TabLayout::Full) || Some(i) == focused;
        let icon_only = !standard && matches!(layout, TabLayout::IconsOnly | TabLayout::Scroll { .. });
        if icon_only {
            let w = ICON_TAB_W;
            match (on, hovered) {
                (true, _) => p.round_rect(x, PILL_Y, w, PILL_H, 5.0, RAISE),
                (false, true) => p.round_rect(x, PILL_Y, w, PILL_H, 5.0, HOVER),
                _ => {}
            }
            if on {
                p.round_rect(x + 6.0, PILL_Y + PILL_H - 2.0, w - 12.0, 2.0, 1.0, accent());
            }
            tab_icon(&mut p, regular, f, win, name, x + 9.0);
            regions.push(Region::span(x, x + w, Hit::Tab(win.id)));
            x += w + TAB_GAP;
            continue;
        }
        // Tab ghi tên app và PID (tiêu đề cửa sổ hay dài và đổi liên tục: tên thư mục, trang web…);
        // rút gọn thì bỏ PID, tên app cắt ngắn hơn.
        let max_title = match layout {
            TabLayout::Shrunk(t) if !standard => t,
            _ => TITLE_MAX,
        };
        let title = p.fit(regular, name, 12.0, max_title);
        let pid = if standard { win.pid.map(|p| p.to_string()).unwrap_or_default() } else { String::new() };
        let title_w = p.measure(regular, &title, 12.0);
        let pid_w = if pid.is_empty() { 0.0 } else { 5.0 + p.measure(regular, &pid, 10.0) };
        let w = 9.0 + TAB_ICON + 7.0 + title_w + pid_w + 9.0 + close_w + 7.0;
        if x + w > tabs_end + 0.5 {
            break; // phòng sai số khi đo lại
        }
        match (on, hovered) {
            (true, _) => p.round_rect(x, PILL_Y, w, PILL_H, 5.0, RAISE),
            (false, true) => p.round_rect(x, PILL_Y, w, PILL_H, 5.0, HOVER),
            _ => {}
        }
        if on {
            p.round_rect(x + 6.0, PILL_Y + PILL_H - 2.0, w - 12.0, 2.0, 1.0, accent());
        }
        let mut tx = x + 9.0;
        tab_icon(&mut p, regular, f, win, name, tx);
        tx += TAB_ICON + 7.0;
        let title_color = match (on || hovered, win.minimized) {
            (true, _) => FG,
            (false, true) => DIM,
            (false, false) => MUTED,
        };
        tx += text(&mut p, regular, &title, 12.0, tx, title_color);
        if !pid.is_empty() {
            tx += 5.0 + text(&mut p, regular, &pid, 10.0, tx + 5.0, DIM);
        }
        tx += 9.0;
        let close_hover = f.hover == Some(Hit::Close(win.id));
        text(&mut p, regular, ICON_CLOSE, 11.0, tx, if close_hover { FG } else { MUTED });
        // Vùng nút đóng đứng trước để được bắt trước vùng tab.
        regions.push(Region::span(tx - 4.0, tx + close_w + 4.0, Hit::Close(win.id)));
        regions.push(Region::span(x, x + w, Hit::Tab(win.id)));
        x += w + TAB_GAP;
    }
    // Nút `N ›` bên phải (N tab ẩn bên phải).
    if let TabLayout::Scroll { first, count } = layout {
        let w = chip(&mut p, regular, f, x, Hit::TabsForward, wins.len() - first - count);
        regions.push(Region::span(x, x + w, Hit::TabsForward));
    }

    (canvas, regions, layout)
}

/// Nút ở một đầu dải tab cuộn được: mũi tên và số tab ẩn phía đó; không còn tab ẩn thì mờ. Trả về
/// bề rộng.
fn chip(p: &mut Painter, regular: &mut Renderer, f: &Frame, x: f32, hit: Hit, hidden: usize) -> f32 {
    let hovered = hidden > 0 && f.hover == Some(hit);
    if hidden > 0 {
        p.round_rect(x, PILL_Y, CHIP_W, PILL_H, 5.0, if hovered { HOVER } else { RAISE });
    }
    let (arrow, back) = match hit {
        Hit::TabsBack => (lucide::CHEVRON_LEFT, true),
        _ => (lucide::CHEVRON_RIGHT, false),
    };
    let color = match (hidden > 0, hovered) {
        (false, _) => DIM,
        (true, true) => FG,
        (true, false) => MUTED,
    };
    let count = if hidden > 0 { hidden.to_string() } else { String::new() };
    let (aw, cw) = (p.measure(regular, arrow, 11.0), p.measure(regular, &count, 11.0));
    let gap = if count.is_empty() { 0.0 } else { 3.0 };
    let mut tx = x + (CHIP_W - aw - gap - cw) / 2.0;
    if back {
        tx += text(p, regular, arrow, 11.0, tx, color) + gap;
        text(p, regular, &count, 11.0, tx, color);
    } else {
        tx += text(p, regular, &count, 11.0, tx, color) + gap;
        text(p, regular, arrow, 11.0, tx, color);
    }
    // Vùng bấm do người gọi thêm: vẫn là vùng của dải tab (lăn chuột trên đó cũng cuộn).
    CHIP_W
}

/// Biểu tượng app trên tab (cửa sổ thu nhỏ thì mờ đi); không có thì chữ cái đầu của tên app.
fn tab_icon(p: &mut Painter, regular: &mut Renderer, f: &Frame, win: &WindowInfo, name: &str, x: f32) {
    match f.tab_icons.get(&win.app_id).and_then(Option::as_ref) {
        Some(icon) => {
            let opacity = if win.minimized { 0.45 } else { 1.0 };
            p.icon_faded(icon, x, (HEIGHT as f32 - 1.0) / 2.0 - TAB_ICON / 2.0, TAB_ICON, opacity);
        }
        None => {
            let letter: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
            let lw = p.measure(regular, &letter, 11.0);
            p.round_rect(x, PILL_Y + 4.0, TAB_ICON, TAB_ICON, 4.0, RAISE);
            text(p, regular, &letter, 11.0, x + (TAB_ICON - lw) / 2.0, if win.minimized { DIM } else { FG });
        }
    }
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
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(n: usize) -> Vec<TabSize> {
        (0..n).map(|i| TabSize { title: 60.0 + i as f32 * 10.0, pid: 30.0, close: 10.0 }).collect()
    }

    #[test]
    fn tabs_shrink_then_become_icons_then_overflow() {
        let t = tabs(4);
        let full = total(t.iter().map(full_w));
        assert_eq!(tab_layout(full, &t, Some(0), 0, false), TabLayout::Full);
        // Thiếu chút ít: bỏ PID, tên vẫn đủ dài; tab đang chọn vẫn đủ.
        let TabLayout::Shrunk(max) = tab_layout(full - 40.0, &t, Some(1), 0, false) else { panic!("phải rút gọn") };
        assert!(max >= TITLE_MIN && max <= TITLE_MAX);
        let shrunk = total(t.iter().enumerate().map(|(i, x)| if i == 1 { full_w(x) } else { shrunk_w(x, max) }));
        assert!(shrunk <= full - 40.0);
        // Không đủ cả khi tên ngắn nhất: chỉ biểu tượng (trừ tab đang chọn).
        let icons = full_w(&t[2]) + TAB_GAP + 3.0 * (ICON_TAB_W + TAB_GAP);
        assert_eq!(tab_layout(icons, &t, Some(2), 0, false), TabLayout::IconsOnly);
        // Không đủ cả biểu tượng: dải tab cuộn được, hai đầu có nút.
        let many = tabs(20);
        let TabLayout::Scroll { first, count } = tab_layout(300.0, &many, None, 0, false) else { panic!("phải cuộn") };
        assert_eq!(first, 0);
        assert!(count as f32 * (ICON_TAB_W + TAB_GAP) + 2.0 * (CHIP_W + TAB_GAP) <= 300.0);
        // Lăn tới cuối: không quá tab cuối.
        assert_eq!(tab_layout(300.0, &many, None, 99, false), TabLayout::Scroll { first: 20 - count, count });
        // Tab đang chọn chiếm chỗ của một tab đủ: thấy ít tab hơn.
        let TabLayout::Scroll { count: with_focus, .. } = tab_layout(300.0, &many, Some(17), 0, false) else { panic!() };
        assert!(with_focus < count);
        // Cửa sổ vừa chọn ở chỗ đang ẩn: cuộn vừa đủ để thấy nó.
        assert_eq!(tab_layout(300.0, &many, Some(17), 0, true), TabLayout::Scroll { first: 18 - with_focus, count: with_focus });
        // Tab đang chọn ở bên trái chỗ đang xem: lùi về nó (số tab thấy tuỳ bề rộng tab đó).
        assert!(matches!(tab_layout(300.0, &many, Some(2), 10, true), TabLayout::Scroll { first: 2, .. }));
        assert_eq!(tab_layout(10.0, &many, None, 0, false), TabLayout::Scroll { first: 0, count: 1 }, "luôn hiện ít nhất một tab");
        assert_eq!(tab_layout(0.0, &[], None, 0, false), TabLayout::Full);
    }
}
