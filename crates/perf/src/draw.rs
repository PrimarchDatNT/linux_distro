//! Vẽ cửa sổ của `tre-perf` bằng CPU, dùng chung cho bản chạy thật và `--preview`. Toạ độ tính bằng
//! pixel logic, nhân `scale` khi vẽ; biểu đồ vẽ theo từng cột điểm ảnh thật (một cột là giá trị lớn
//! nhất của các khung trong khoảng thời gian của nó) nên sắc nét ở mọi tỉ lệ, lỡ nhịp không bị lấp.
//!
//! Từ trên xuống: thanh tiêu đề (màn hình, khoảng 10 / 30 giây, tạm dừng, lưu), dòng tóm tắt, ba
//! biểu đồ (khoảng cách giữa hai khung; CPU dựng cảnh và lúc màn hình hiện; số khung mỗi giây), các
//! app vẽ trong khoảng đó (mỗi lần vẽ một vạch, thẳng hàng với biểu đồ), trục thời gian, dòng chi
//! tiết của khung dưới con trỏ.

use textrender::{Canvas, Renderer, Rgb};
use ui_kit::palette::{accent, DIM, FG, HOVER, LINE, MUTED, on_accent, PAGE, RAISE, RED, SELECTED, SURFACE, YELLOW};
use ui_kit::{Painter, Region, fonts, lucide};

use crate::model::{Column, Timeline};

/// Màu cột thời gian dựng cảnh.
const RENDER: Rgb = [0x6c, 0x8e, 0xbf];
/// Phần chép ảnh của app lên GPU, ở chân cột dựng cảnh.
const UPLOAD: Rgb = [0xc8, 0x8a, 0x4e];
/// GPU vẽ sau khi CPU xong, nối trên cột dựng cảnh.
const GPU: Rgb = [0x3e, 0x52, 0x70];
/// Nền cột số khung mỗi giây.
const FPS_FILL: Rgb = [0x2b, 0x4f, 0x3c];
/// Khung đúng nhịp: xanh lá cố định (màu trạng thái, không theo màu nhấn người dùng chọn: màu nhấn
/// đỏ thì "on time" lẫn với "missed vblank"), khớp với nền `FPS_FILL`.
const ON_TIME: Rgb = ui_kit::palette::ACCENT_DEFAULT;

const PAD: f32 = 16.0;
const HEADER_H: f32 = 52.0;
const SUMMARY_H: f32 = 26.0;
const TITLE_H: f32 = 26.0;
const INTERVAL_H: f32 = 150.0;
const TIMING_H: f32 = 90.0;
const FPS_H: f32 = 56.0;
const APP_ROW: f32 = 20.0;
const AXIS_H: f32 = 22.0;
const READOUT_H: f32 = 34.0;
/// Cột bên trái (tên app) và bên phải (nhãn trục, số lần vẽ mỗi giây) của vùng biểu đồ.
const GUTTER_L: f32 = 150.0;
const GUTTER_R: f32 = 64.0;

/// Cỡ cửa sổ mặc định và nhỏ nhất (pixel logic).
pub const DEFAULT_SIZE: (u32, u32) = (1100, 720);
pub const MIN_SIZE: (u32, u32) = (760, 600);

pub struct Fonts {
    regular: Renderer,
    bold: Renderer,
}

impl Fonts {
    /// Font chung của KDE (thường và đậm) như thanh bar; biểu tượng lấy từ font Lucide.
    pub fn load() -> Option<Self> {
        let pair = fonts::load_pair((400.0, 600.0), fonts::NERD_BOLD)?;
        Some(Self { regular: pair.first, bold: pair.second })
    }
}

/// Chỗ bấm được.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Sang màn hình kế tiếp.
    Output,
    /// Khoảng thời gian (giây).
    Span(u32),
    Pause,
    Save,
}

/// Những gì cần để vẽ một khung hình của cửa sổ.
pub struct View<'a> {
    pub timeline: &'a Timeline,
    pub output: u8,
    /// Khoảng thời gian hiện (giây).
    pub span: f64,
    /// Cạnh phải trục thời gian (giờ compositor): lần trả lời mới nhất, hoặc lúc bấm tạm dừng.
    pub end: f64,
    pub paused: bool,
    pub connected: bool,
    /// Con trỏ chuột (pixel logic).
    pub pointer: Option<(f32, f32)>,
    /// Dòng báo ở góc dưới bên phải (đã lưu tệp, mất kết nối…).
    pub notice: Option<&'a str>,
}

pub struct Drawn {
    pub canvas: Canvas,
    pub regions: Vec<Region<Hit>>,
}

/// Vùng biểu đồ theo chiều ngang, và cách đổi giữa thời gian và cột điểm ảnh thật.
#[derive(Clone, Copy)]
struct Plot {
    /// Pixel thật đầu tiên và số cột.
    px0: i32,
    n: usize,
    from: f64,
    to: f64,
    k: f32,
}

impl Plot {
    fn x_of(&self, t: f64) -> f32 {
        (self.px0 as f64 + (t - self.from) / (self.to - self.from) * self.n as f64) as f32 / self.k
    }

    /// Cột dưới hoành độ `x` (pixel logic), nếu nằm trong vùng biểu đồ.
    fn column_at(&self, x: f32) -> Option<usize> {
        let c = (x * self.k).floor() as i32 - self.px0;
        (c >= 0 && (c as usize) < self.n).then_some(c as usize)
    }

    fn t_of_column(&self, c: usize) -> f64 {
        self.from + (c as f64 + 0.5) / self.n as f64 * (self.to - self.from)
    }
}

pub fn draw(fonts: &mut Fonts, v: &View, width: u32, height: u32, scale: f32) -> Drawn {
    let k = scale;
    let (w, h) = (width as f32, height as f32);
    let mut canvas = Canvas::new((w * k).round() as u32, (h * k).round() as u32, PAGE);
    let mut regions = Vec::new();
    let mut p = Painter::new(&mut canvas, k);
    header(&mut p, fonts, v, w, &mut regions);

    let x0 = PAD + GUTTER_L;
    let x1 = w - PAD - GUTTER_R;
    let px0 = (x0 * k).round() as i32;
    let n = (((x1 * k).round() as i32) - px0).max(1) as usize;
    let plot = Plot { px0, n, from: v.end - v.span, to: v.end, k };
    let refresh = match v.timeline.refresh_ms(v.output) {
        r if r > 0.0 => r,
        _ => 1000.0 / 60.0,
    };
    let cols = v.timeline.columns(v.output, plot.from, plot.to, n);
    let hover_col = v.pointer.and_then(|(x, y)| (y >= HEADER_H + SUMMARY_H && y < h - READOUT_H).then(|| plot.column_at(x)).flatten());

    let mut y = HEADER_H;
    summary(&mut p, fonts, v, plot, y, w);
    y += SUMMARY_H;

    // Khoảng cách giữa hai khung.
    title(&mut p, fonts, "Frame interval", &[("on time", ON_TIME), ("missed vblank", RED), ("idle or late", DIM)], y);
    y += TITLE_H;
    let top = y;
    interval_chart(&mut p, fonts, &cols, plot, refresh, y, INTERVAL_H, x1);
    if cols.iter().all(|c| c.presented == 0) {
        let msg = if v.connected { "No frames on this screen in this time" } else { "Not connected to TRE" };
        p.centered(&mut fonts.regular, msg, 13.0, (x0 + x1) / 2.0, y + INTERVAL_H / 2.0, DIM);
    }
    y += INTERVAL_H;

    // CPU dựng cảnh và lúc màn hình hiện.
    title(
        &mut p,
        fonts,
        "Render and present",
        &[("upload", UPLOAD), ("render (CPU)", RENDER), ("GPU", GPU), ("until on screen", YELLOW)],
        y,
    );
    y += TITLE_H;
    timing_chart(&mut p, fonts, &cols, plot, refresh, y, TIMING_H, x1);
    y += TIMING_H;

    // Số khung mỗi giây.
    title(&mut p, fonts, "Frames per second", &[], y);
    y += TITLE_H;
    fps_chart(&mut p, fonts, v, plot, refresh, y, FPS_H, x1);
    y += FPS_H;
    axis(&mut p, fonts, plot, v.span, y - 4.0, x1);
    y += AXIS_H - 4.0;

    // App vẽ trong khoảng này.
    title(&mut p, fonts, "Apps drawing (commits)", &[], y);
    y += TITLE_H;
    let rows_room = ((h - READOUT_H - 6.0 - y) / APP_ROW).floor().max(0.0) as usize;
    let apps = v.timeline.apps(plot.from, plot.to, n);
    let shown = apps.len().min(rows_room);
    for (i, app) in apps.iter().take(shown).enumerate() {
        app_row(&mut p, fonts, app, plot, v.span, y + i as f32 * APP_ROW, x1);
    }
    if apps.is_empty() {
        p.text_mid(&mut fonts.regular, "No window drew in this time", 12.0, x0, y + APP_ROW / 2.0, DIM);
    } else if apps.len() > shown && shown > 0 {
        let more = format!("+{} more", apps.len() - shown);
        p.right(&mut fonts.regular, &more, 11.0, x0 - 8.0, y + shown as f32 * APP_ROW - APP_ROW / 2.0, DIM);
    }
    let bottom = y + shown.max(1) as f32 * APP_ROW;

    if let Some(c) = hover_col {
        let (ty, by) = ((top * k).round() as i32, (bottom * k).round() as i32);
        p.canvas.fill_rect(plot.px0 + c as i32, ty, 1, (by - ty).max(0) as u32, FG);
    }
    readout(&mut p, fonts, v, plot, hover_col, refresh, h, w);
    drop(p);
    Drawn { canvas, regions }
}

// ----- thanh tiêu đề -----

fn header(p: &mut Painter, f: &mut Fonts, v: &View, w: f32, regions: &mut Vec<Region<Hit>>) {
    let cy = HEADER_H / 2.0;
    p.text_mid(&mut f.regular, lucide::ACTIVITY, 18.0, PAD, cy, accent());
    let mut x = PAD + 28.0;
    x += p.text_mid(&mut f.bold, "Performance", 15.0, x, cy, FG) + 20.0;

    // Màn hình đang xem (bấm: màn hình kế tiếp).
    let name = v.timeline.outputs.get(v.output as usize).cloned().unwrap_or_else(|| "No screen".into());
    let hz = match v.timeline.refresh_ms(v.output) {
        r if r > 0.0 => format!("{name} · {:.0} Hz", 1000.0 / r),
        _ => name,
    };
    let many = v.timeline.outputs.len() > 1;
    let tw = p.measure(&mut f.regular, &hz, 13.0);
    let bw = tw + 24.0 + if many { 18.0 } else { 0.0 };
    let hovered = hit_at(v.pointer, x, cy - 15.0, bw, 30.0);
    p.round_rect(x, cy - 15.0, bw, 30.0, 8.0, if hovered && many { HOVER } else { RAISE });
    p.text_mid(&mut f.regular, &hz, 13.0, x + 12.0, cy, FG);
    if many {
        p.text_mid(&mut f.regular, lucide::CHEVRON_RIGHT, 13.0, x + 12.0 + tw + 4.0, cy, MUTED);
        regions.push(Region::rect(x, cy - 15.0, bw, 30.0, Hit::Output));
    }
    x += bw + 12.0;

    // 10 giây / 30 giây.
    for secs in [10u32, 30] {
        let label = format!("{secs} s");
        let bw = 52.0;
        let selected = (v.span - secs as f64).abs() < 0.5;
        let hovered = hit_at(v.pointer, x, cy - 15.0, bw, 30.0);
        let bg = if selected { SELECTED } else if hovered { HOVER } else { RAISE };
        p.round_rect(x, cy - 15.0, bw, 30.0, 8.0, bg);
        let font = if selected { &mut f.bold } else { &mut f.regular };
        p.centered(font, &label, 13.0, x + bw / 2.0, cy, if selected { FG } else { MUTED });
        regions.push(Region::rect(x, cy - 15.0, bw, 30.0, Hit::Span(secs)));
        x += bw + 6.0;
    }

    // Bên phải: tạm dừng, lưu.
    let mut right = w - PAD;
    for (hit, icon, label) in [
        (Hit::Save, lucide::SAVE, "Save"),
        (Hit::Pause, if v.paused { lucide::PLAY } else { lucide::PAUSE }, if v.paused { "Resume" } else { "Pause" }),
    ] {
        let tw = p.measure(&mut f.regular, label, 13.0);
        let bw = tw + 46.0;
        let bx = right - bw;
        let hovered = hit_at(v.pointer, bx, cy - 15.0, bw, 30.0);
        let active = hit == Hit::Pause && v.paused;
        let bg = if active { accent() } else if hovered { HOVER } else { RAISE };
        let fg = if active { on_accent() } else { FG };
        p.round_rect(bx, cy - 15.0, bw, 30.0, 8.0, bg);
        p.text_mid(&mut f.regular, icon, 14.0, bx + 12.0, cy, fg);
        p.text_mid(&mut f.regular, label, 13.0, bx + 34.0, cy, fg);
        regions.push(Region::rect(bx, cy - 15.0, bw, 30.0, hit));
        right = bx - 8.0;
    }
}

fn hit_at(pointer: Option<(f32, f32)>, x: f32, y: f32, w: f32, h: f32) -> bool {
    pointer.is_some_and(|(px, py)| px >= x && px < x + w && py >= y && py < y + h)
}

// ----- tóm tắt -----

fn summary(p: &mut Painter, f: &mut Fonts, v: &View, plot: Plot, y: f32, w: f32) {
    let s = v.timeline.summary(v.output, plot.from, plot.to);
    let cy = y + SUMMARY_H / 2.0 - 4.0;
    let ms = |x: Option<f32>| x.map_or_else(|| "–".to_string(), |x| format!("{x:.1} ms"));
    let mut items: Vec<(String, &str, Rgb)> = vec![
        (format!("{:.1}", s.fps), "fps", FG),
        (s.missed.to_string(), "missed", if s.missed > 0 { RED } else { FG }),
        (ms(s.interval_p95), "interval p95", FG),
        (s.render_p95.map_or_else(|| "–".to_string(), |x| format!("{x:.2} ms")), "render p95", FG),
        (ms(s.latency_p95), "present p95", FG),
    ];
    if let Some(u) = s.import_p95 {
        items.push((format!("{u:.2} ms"), "upload p95", FG));
    }
    if let Some(g) = s.gpu_p95 {
        items.push((format!("{g:.2} ms"), "GPU p95", FG));
    }
    if let Some(pct) = s.cursor_plane_pct {
        items.push((format!("{pct:.0}%"), "hw cursor", FG));
    }
    if s.direct > 0 {
        items.push((s.direct.to_string(), "direct scanout", FG));
    }
    let mut x = PAD;
    for (value, label, color) in items {
        if x > w - PAD - 80.0 {
            break;
        }
        x += p.text_mid(&mut f.bold, &value, 13.0, x, cy, color) + 5.0;
        x += p.text_mid(&mut f.regular, label, 12.0, x, cy, MUTED) + 22.0;
    }
}

// ----- biểu đồ -----

fn title(p: &mut Painter, f: &mut Fonts, text: &str, legend: &[(&str, Rgb)], y: f32) {
    let cy = y + TITLE_H / 2.0 + 2.0;
    let mut x = PAD + p.text_mid(&mut f.bold, text, 12.5, PAD, cy, FG) + 18.0;
    for (label, color) in legend {
        p.round_rect(x, cy - 4.0, 8.0, 8.0, 2.0, *color);
        x += 13.0 + p.text_mid(&mut f.regular, label, 11.5, x + 13.0, cy, MUTED) + 14.0;
    }
}

/// Nền của một biểu đồ, các vạch giây, nhãn trục bên phải.
fn chart_bg(p: &mut Painter, f: &mut Fonts, plot: Plot, y: f32, h: f32, x1: f32, lines: &[(f32, String)]) {
    let x0 = plot.px0 as f32 / plot.k;
    p.round_rect(x0 - 4.0, y, x1 - x0 + 8.0, h - 6.0, 6.0, SURFACE);
    let k = plot.k;
    let (ty, by) = ((y * k).round() as i32, ((y + h - 6.0) * k).round() as i32);
    for t in second_marks(plot) {
        let x = (plot.x_of(t) * k).round() as i32;
        p.canvas.fill_rect(x, ty, 1, (by - ty) as u32, PAGE);
    }
    for (frac, label) in lines {
        let ly = y + (h - 6.0) * (1.0 - frac);
        p.canvas.fill_rect(plot.px0, (ly * k).round() as i32, plot.n as u32, 1, LINE);
        p.text_mid(&mut f.regular, label, 11.0, x1 + 10.0, ly, DIM);
    }
}

/// Mốc thời gian có vạch dọc: mỗi giây (khoảng 10 giây) hoặc mỗi 5 giây.
fn second_marks(plot: Plot) -> Vec<f64> {
    let step = if plot.to - plot.from > 15.0 { 5.0 } else { 1.0 };
    (1..)
        .map(|i| plot.to - i as f64 * step)
        .take_while(|t| *t > plot.from)
        .collect()
}

/// Cột `c` cao `frac` (0…1) của một biểu đồ ở `y`, cao `h`, màu `color`.
fn bar(p: &mut Painter, plot: Plot, c: usize, frac: f32, y: f32, h: f32, color: Rgb) {
    let k = plot.k;
    let base = ((y + h - 6.0) * k).round() as i32;
    let top = ((y + (h - 6.0) * (1.0 - frac.clamp(0.0, 1.0))) * k).round() as i32;
    p.canvas.fill_rect(plot.px0 + c as i32, top, 1, (base - top).max(1) as u32, color);
}

fn interval_chart(p: &mut Painter, f: &mut Fonts, cols: &[Column], plot: Plot, refresh: f32, y: f32, h: f32, x1: f32) {
    let max = refresh * 3.0;
    chart_bg(p, f, plot, y, h, x1, &[(1.0 / 3.0, format!("{refresh:.1} ms")), (2.0 / 3.0, format!("{:.1} ms", refresh * 2.0))]);
    let k = plot.k;
    for (c, col) in cols.iter().enumerate() {
        match col.interval {
            Some(iv) => {
                let color = if col.missed > 0 { RED } else { ON_TIME };
                bar(p, plot, c, iv / max, y, h, color);
                if iv > max {
                    p.canvas.fill_rect(plot.px0 + c as i32, (y * k).round() as i32, 1, (3.0 * k).round() as u32, RED);
                }
            }
            None if col.presented > 0 && col.after_idle => bar(p, plot, c, 0.04, y, h, DIM),
            None => {}
        }
    }
}

fn timing_chart(p: &mut Painter, f: &mut Fonts, cols: &[Column], plot: Plot, refresh: f32, y: f32, h: f32, x1: f32) {
    let max = refresh;
    chart_bg(p, f, plot, y, h, x1, &[(0.5, format!("{:.1} ms", refresh / 2.0)), (1.0, format!("{refresh:.1} ms"))]);
    let k = plot.k;
    // Chồng từ dưới lên: chép ảnh, phần còn lại của CPU, rồi GPU (vẽ cột dài trước, ngắn đè lên).
    for (c, col) in cols.iter().enumerate() {
        if let Some(b) = col.busy {
            bar(p, plot, c, b / max, y, h, GPU);
        }
        if let Some(r) = col.render {
            bar(p, plot, c, r / max, y, h, RENDER);
        }
        if let Some(u) = col.import.filter(|&u| u * k / max * (h - 6.0) >= 0.5) {
            bar(p, plot, c, u / max, y, h, UPLOAD);
        }
    }
    // Lúc hiện: chấm vàng (vẽ sau để không bị cột che).
    let dot = k.round().max(1.0) as i32 + 1;
    for (c, col) in cols.iter().enumerate() {
        if let Some(l) = col.latency {
            let ly = y + (h - 6.0) * (1.0 - (l / max).clamp(0.0, 1.0));
            p.canvas.fill_rect(plot.px0 + c as i32, (ly * k).round() as i32 - dot / 2, 1, dot as u32, YELLOW);
        }
    }
}

fn fps_chart(p: &mut Painter, f: &mut Fonts, v: &View, plot: Plot, refresh: f32, y: f32, h: f32, x1: f32) {
    let hz = 1000.0 / refresh;
    chart_bg(p, f, plot, y, h, x1, &[(1.0, format!("{hz:.0}"))]);
    let per_second = v.timeline.fps_per_second(v.output, plot.from, plot.to);
    let k = plot.k;
    let secs = per_second.len();
    for (i, &count) in per_second.iter().enumerate() {
        let back = (secs - 1 - i) as f64;
        let (a, b) = (plot.x_of(plot.to - back - 1.0).max(plot.px0 as f32 / k), plot.x_of(plot.to - back));
        let frac = (count as f32 / hz).clamp(0.0, 1.0);
        let top = y + (h - 6.0) * (1.0 - frac);
        let (pa, pb) = ((a * k).round() as i32 + 1, (b * k).round() as i32);
        let (pt, pbase) = ((top * k).round() as i32, ((y + h - 6.0) * k).round() as i32);
        if pb > pa && count > 0 {
            p.canvas.fill_rect(pa, pt, (pb - pa) as u32, (pbase - pt).max(1) as u32, FPS_FILL);
            p.canvas.fill_rect(pa, pt, (pb - pa) as u32, (2.0 * k).round().max(1.0) as u32, ON_TIME);
        }
        if b - a >= 24.0 && count > 0 {
            let ty = if frac > 0.5 { top + 9.0 } else { top - 8.0 };
            p.centered(&mut f.regular, &count.to_string(), 10.5, (a + b) / 2.0, ty, if frac > 0.5 { FG } else { MUTED });
        }
    }
}

fn app_row(p: &mut Painter, f: &mut Fonts, app: &crate::model::AppRow, plot: Plot, span: f64, y: f32, x1: f32) {
    let cy = y + APP_ROW / 2.0;
    let label = match app.pid {
        Some(pid) => format!("{} · {pid}", app.name),
        None => app.name.clone(),
    };
    let label = p.fit(&mut f.regular, &label, 12.0, GUTTER_L - 14.0);
    p.text_mid(&mut f.regular, &label, 12.0, PAD, cy, FG);
    let k = plot.k;
    let (ty, th) = (((y + 3.0) * k).round() as i32, ((APP_ROW - 6.0) * k).round() as u32);
    p.canvas.fill_rect(plot.px0, ((y + APP_ROW - 1.0) * k).round() as i32, plot.n as u32, 1, SURFACE);
    for (c, &tick) in app.ticks.iter().enumerate() {
        if tick {
            p.canvas.fill_rect(plot.px0 + c as i32, ty, 1, th, MUTED);
        }
    }
    let rate = app.commits as f64 / span.max(1e-3);
    let rate = if rate >= 10.0 { format!("{rate:.0}/s") } else { format!("{rate:.1}/s") };
    p.text_mid(&mut f.regular, &rate, 11.5, x1 + 10.0, cy, MUTED);
}

fn axis(p: &mut Painter, f: &mut Fonts, plot: Plot, span: f64, y: f32, x1: f32) {
    let cy = y + AXIS_H / 2.0;
    for t in second_marks(plot) {
        let ago = plot.to - t;
        if span > 15.0 || (ago as i64) % 2 == 0 {
            p.centered(&mut f.regular, &format!("−{ago:.0} s"), 11.0, plot.x_of(t), cy, DIM);
        }
    }
    p.right(&mut f.regular, "now", 11.0, x1, cy, DIM);
}

// ----- dòng chi tiết -----

fn readout(p: &mut Painter, f: &mut Fonts, v: &View, plot: Plot, hover: Option<usize>, refresh: f32, h: f32, w: f32) {
    let y = h - READOUT_H;
    let k = p.scale;
    p.canvas.fill_rect(0, (y * k).round() as i32, (w * k).round() as u32, 1, LINE);
    let cy = y + READOUT_H / 2.0;
    let mut right = w - PAD;
    if let Some(notice) = v.notice {
        let nw = p.measure(&mut f.regular, notice, 12.0);
        p.text_mid(&mut f.regular, notice, 12.0, right - nw, cy, YELLOW);
        right -= nw + 16.0;
    }
    let text = match hover {
        None => {
            let hint = if v.paused { "Paused · hover the charts for frame details · Space resumes" } else { "Hover the charts for frame details · Space pauses · Ctrl+S saves" };
            p.text_mid(&mut f.regular, hint, 12.0, PAD, cy, DIM);
            return;
        }
        Some(c) => {
            let t = plot.t_of_column(c);
            let within = ((plot.to - plot.from) / plot.n as f64 * 3.0).max(refresh as f64 / 1000.0);
            match v.timeline.nearest_frame(v.output, t, within) {
                Some(fr) => frame_details(v.timeline, fr, plot.to),
                None => format!("−{:.2} s · no frame on this screen", plot.to - t),
            }
        }
    };
    let text = p.fit(&mut f.regular, &text, 12.0, right - PAD);
    p.text_mid(&mut f.regular, &text, 12.0, PAD, cy, FG);
}

/// KiB thành chữ gọn: "640 KB", "31.6 MB".
fn size(kb: u32) -> String {
    if kb >= 1024 { format!("{:.1} MB", kb as f32 / 1024.0) } else { format!("{kb} KB") }
}

/// Dòng chi tiết của một khung: lúc nào, cách khung trước, lỡ nhịp, CPU, lúc hiện, app vẽ ngay trước.
pub fn frame_details(tl: &Timeline, fr: &ipc::TraceFrame, end: f64) -> String {
    let mut s = format!("#{} · −{:.2} s", fr.seq, end - fr.t);
    match fr.interval_ms {
        Some(iv) if fr.missed > 0 => s += &format!(" · interval {iv:.1} ms (missed {})", fr.missed),
        Some(iv) => s += &format!(" · interval {iv:.1} ms"),
        None => s += " · after idle or a late change (not counted)",
    }
    s += &format!(" · render {:.2} ms", fr.render_ms);
    if fr.upload_kb > 0 {
        s += &format!(" (upload {:.2} ms, {})", fr.import_ms, size(fr.upload_kb));
    }
    if let Some(g) = fr.gpu_ms {
        s += &format!(" · GPU +{g:.2} ms");
    }
    if let Some(l) = fr.latency_ms {
        s += &format!(" · on screen after {l:.1} ms");
    }
    s += &format!(" · {} elements", fr.elements);
    if fr.direct {
        s += " · direct scanout";
    } else if fr.cursor_plane {
        s += " · hw cursor";
    }
    // App vẽ từ khung trước tới khung này.
    let since = fr.t - fr.interval_ms.unwrap_or(fr.refresh_ms) as f64 / 1000.0;
    let apps = tl.commits_between(since, fr.t);
    if !apps.is_empty() {
        let list: Vec<String> = apps.iter().map(|(name, n)| if *n > 1 { format!("{name} ×{n}") } else { name.clone() }).collect();
        s += &format!(" · drew: {}", list.join(", "));
    }
    s
}
