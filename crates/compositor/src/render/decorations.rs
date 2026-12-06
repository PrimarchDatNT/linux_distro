#![cfg(target_os = "linux")]
//! Ảnh thanh tiêu đề và viền do compositor vẽ cho cửa sổ tự do (Desktop 3, lớp nổi), khung xem
//! trước khi kéo chạm mép (Desktop 3) hay kéo sang ô khác (Desktop 2), viền màu nhấn quanh ô đang
//! chọn ở Desktop 2: giữ trên GPU giữa các khung hình. Chỗ bấm, chỗ rê chuột ở `state::decor`; vẽ
//! chữ thanh tiêu đề bằng CPU ở `ui::titlebar`.

use std::collections::HashMap;

use layout::WinId;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::solid::SolidColorBuffer;
use smithay::desktop::Window;
use smithay::utils::{Rectangle, Transform};
use ui_kit::palette::{self, rgba};

use crate::state::desks::Rectangle32;
use crate::ui::titlebar::{self, Fonts, Spec};

/// Một cửa sổ cần vẽ thanh tiêu đề: mã, cửa sổ, khung (pixel logic trên cả màn hình), trạng thái.
pub type DecoSpec = (WinId, Window, Rectangle32, Spec);

const BORDER: [f32; 4] = rgba(palette::LINE, 1.0);

/// Màu nhấn với độ trong suốt `a` (màu đã nhân sẵn với độ trong suốt, như bộ vẽ cần).
fn accent(a: f32) -> [f32; 4] {
    rgba(palette::accent(), a)
}

/// Viền khung xem trước dày chừng này pixel.
const PREVIEW_LINE: i32 = 2;

/// Thanh tiêu đề và viền của một cửa sổ, sẵn sàng để vẽ.
pub struct DecoFrame {
    pub window: Window,
    /// Khung (thanh tiêu đề + nội dung), pixel logic trên cả màn hình.
    pub frame: Rectangle32,
    pub maximized: bool,
    spec: Option<(Spec, u64)>,
    /// Ảnh thanh tiêu đề và kích thước của nó (pixel thật).
    pub title: Option<(MemoryRenderBuffer, (i32, i32))>,
    /// Viền trên, dưới, trái, phải.
    pub borders: [SolidColorBuffer; 4],
}

impl DecoFrame {
    fn new(window: Window) -> Self {
        Self {
            window,
            frame: Rectangle::default(),
            maximized: false,
            spec: None,
            title: None,
            borders: Default::default(),
        }
    }

    /// Vị trí (pixel logic, trên cả màn hình) của từng viền, cùng thứ tự với `borders`.
    pub fn border_rects(&self) -> [Rectangle32; 4] {
        let f = self.frame;
        let (x, y, w, h) = (f.loc.x, f.loc.y, f.size.w, f.size.h);
        [
            Rectangle::new((x - 1, y - 1).into(), (w + 2, 1).into()),
            Rectangle::new((x - 1, y + h).into(), (w + 2, 1).into()),
            Rectangle::new((x - 1, y).into(), (1, h).into()),
            Rectangle::new((x + w, y).into(), (1, h).into()),
        ]
    }
}

/// Khung xem trước ô cửa sổ sẽ được xếp vào khi thả chuột (kéo chạm mép màn hình).
#[derive(Default)]
pub struct SnapPreview {
    pub rect: Option<Rectangle32>,
    pub fill: SolidColorBuffer,
    /// Viền trên, dưới, trái, phải.
    pub lines: [SolidColorBuffer; 4],
}

impl SnapPreview {
    /// Đặt khung ở `rect` (không có: không vẽ), tô màu nhấn hiện tại.
    fn set(&mut self, rect: Option<Rectangle32>) {
        self.rect = rect;
        if let Some((fill, lines)) = self.rects() {
            self.fill.update(fill.size, accent(0.16));
            for (buffer, rect) in self.lines.iter_mut().zip(lines) {
                buffer.update(rect.size, accent(0.85));
            }
        }
    }

    /// Vị trí (pixel logic, trên cả màn hình) của nền và từng viền.
    pub fn rects(&self) -> Option<(Rectangle32, [Rectangle32; 4])> {
        let r = self.rect?;
        let t = PREVIEW_LINE;
        let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
        let line = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        Some((
            line(x + t, y + t, w - 2 * t, h - 2 * t),
            [line(x, y, w, t), line(x, y + h - t, w, t), line(x, y + t, t, h - 2 * t), line(x + w - t, y + t, t, h - 2 * t)],
        ))
    }
}

/// Viền màu nhấn quanh ô đang chọn ở Desktop 2, nằm trong khe giữa các ô (không đè lên app).
#[derive(Default)]
pub struct TileRing {
    /// Cửa sổ của ô đang chọn; `None`: không vẽ.
    pub window: Option<Window>,
    /// Viền trên, dưới, trái, phải (pixel logic, trên cả màn hình).
    pub rects: [Rectangle32; 4],
    pub lines: [SolidColorBuffer; 4],
}

/// Ảnh thanh tiêu đề và viền của các cửa sổ đang hiện, giữ lại giữa các khung hình (chỉ vẽ lại khi
/// có gì đổi).
#[derive(Default)]
pub struct DecoCache {
    /// Nạp font lần đầu cần vẽ; `Some(None)` là đã thử mà không có font.
    fonts: Option<Option<Fonts>>,
    frames: HashMap<WinId, DecoFrame>,
    pub preview: SnapPreview,
    /// Chỗ thả khi kéo một ô ở Desktop 2 sang chỗ khác.
    pub drop: SnapPreview,
    pub ring: TileRing,
}

impl DecoCache {
    /// Thanh tiêu đề của cửa sổ `window`, nếu có.
    pub fn frame_for(&self, window: &Window) -> Option<&DecoFrame> {
        self.frames.values().find(|f| &f.window == window)
    }

    /// Viền ô đang chọn, nếu `window` là cửa sổ của ô đó.
    pub fn ring_for(&self, window: &Window) -> Option<&TileRing> {
        self.ring.window.as_ref().filter(|w| *w == window).map(|_| &self.ring)
    }

    /// Chuẩn bị phần của Desktop 2 cho lần vẽ tới: viền dày `t` quanh ô `rect` của cửa sổ đang chọn
    /// (`ring`), khung xem trước chỗ thả `drop`.
    pub fn update_tiles(&mut self, ring: Option<(Window, Rectangle32, i32)>, drop: Option<Rectangle32>) {
        self.ring.window = None;
        if let Some((window, r, t)) = ring {
            let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
            let line = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
            self.ring.rects =
                [line(x - t, y - t, w + 2 * t, t), line(x - t, y + h, w + 2 * t, t), line(x - t, y, t, h), line(x + w, y, t, h)];
            for (buffer, rect) in self.ring.lines.iter_mut().zip(self.ring.rects) {
                buffer.update(rect.size, accent(1.0));
            }
            self.ring.window = Some(window);
        }
        self.drop.set(drop);
    }

    /// Chuẩn bị thanh tiêu đề và viền cho lần vẽ tới (`wanted`: cửa sổ cần vẽ, khung và trạng thái
    /// của nó), và khung xem trước `preview`; `scale`: tỉ lệ màn hình. Chỉ vẽ lại ảnh khi tên, cỡ,
    /// trạng thái hay nút đang rê chuột đổi.
    pub fn update(&mut self, wanted: Vec<DecoSpec>, preview: Option<Rectangle32>, scale: f64) {
        self.preview.set(preview);

        let DecoCache { fonts, frames, .. } = self;
        frames.retain(|id, _| wanted.iter().any(|(w, ..)| w == id));
        for (id, window, frame, spec) in wanted {
            let focused = spec.focused;
            let entry = frames.entry(id).or_insert_with(|| DecoFrame::new(window.clone()));
            entry.window = window;
            entry.frame = frame;
            entry.maximized = spec.maximized;
            let key = (spec, scale.to_bits());
            if entry.spec.as_ref() != Some(&key) {
                let fonts = fonts.get_or_insert_with(Fonts::load).as_mut();
                let canvas = titlebar::draw(fonts, &key.0, scale as f32);
                let argb = ui_kit::pixels::to_bgrx(&canvas);
                let size = (canvas.width as i32, canvas.height as i32);
                let opaque = vec![Rectangle::from_size(size.into())];
                let buffer = MemoryRenderBuffer::from_slice(&argb, Fourcc::Argb8888, size, 1, Transform::Normal, Some(opaque));
                entry.title = Some((buffer, size));
                entry.spec = Some(key);
            }
            let color = if focused { accent(1.0) } else { BORDER };
            let rects = entry.border_rects();
            for (buffer, rect) in entry.borders.iter_mut().zip(rects) {
                buffer.update(rect.size, color);
            }
        }
    }
}
