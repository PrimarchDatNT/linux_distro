//! Chữ trong shell được vẽ bằng `textrender` theo kiểu mặc định của distro
//! (`Settings::RECOMMENDED`, kiểu 5 trong font-lab), không qua cosmic-text của iced.
//!
//! Mỗi đoạn chữ được render thành ảnh độ phủ ở độ phân giải thật của màn hình, tô màu chữ,
//! rồi iced vẽ ảnh đó. iced trộn màu tuyến tính (đã tắt `web-colors` trong Cargo.toml),
//! khớp với cách trộn của kiểu 5. Máy chưa cài font RobotoMono Nerd Font Propo thì quay về
//! chữ của iced.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use iced::advanced::image as img;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::widget::image::{FilterMethod, Handle};
use iced::widget::text;
use iced::{Color, Element, Length, Rectangle, Size, mouse};
use textrender::{Font, Renderer, Settings};

use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular = 0,
    Medium = 1,
    Bold = 2,
}

const FILES: [&str; 3] = [
    "RobotoMonoNerdFontPropo-Regular.ttf",
    "RobotoMonoNerdFontPropo-Medium.ttf",
    "RobotoMonoNerdFontPropo-Bold.ttf",
];

fn find_font(file: &str) -> Option<Font> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        for d in ["Library/Fonts", ".local/share/fonts", ".fonts"] {
            dirs.push(PathBuf::from(&home).join(d));
        }
    }
    for d in ["/Library/Fonts", "/usr/share/fonts/TTF", "/usr/share/fonts/truetype", "/usr/local/share/fonts"] {
        dirs.push(PathBuf::from(d));
    }
    dirs.iter().find_map(|d| Font::from_file(d.join(file), 0).ok().flatten())
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    lines: Vec<String>,
    size: u32,
    line_height: u32,
    weight: Weight,
    color: [u8; 4],
}

struct Rendered {
    handle: Handle,
    width: u32,
    height: u32,
    origin_x: i32,
    origin_y: i32,
}

/// Giữ font, bộ render và ảnh chữ đã tô màu. Dùng chung qua `Rc` cho mọi `Label`.
pub struct Typesetter {
    engines: Option<RefCell<[Renderer; 3]>>,
    scale: Cell<f32>,
    images: RefCell<HashMap<Key, Rc<Rendered>>>,
}

pub type Ts = Rc<Typesetter>;

impl Typesetter {
    pub fn new() -> Ts {
        let engines = find_font(FILES[0]).map(|regular| {
            let medium = find_font(FILES[1]).unwrap_or_else(|| regular.clone());
            let bold = find_font(FILES[2]).unwrap_or_else(|| regular.clone());
            let s = Settings::RECOMMENDED;
            RefCell::new([Renderer::new(regular, s), Renderer::new(medium, s), Renderer::new(bold, s)])
        });
        Rc::new(Self { engines, scale: Cell::new(1.0), images: RefCell::new(HashMap::new()) })
    }

    pub fn is_active(&self) -> bool {
        self.engines.is_some()
    }

    /// Đổi tỉ lệ màn hình (1 với màn thường, 2 với màn Retina). Ảnh cũ không dùng nữa nên xoá.
    pub fn set_scale(&self, scale: f32) {
        if scale > 0.0 && scale != self.scale.get() {
            self.scale.set(scale);
            self.images.borrow_mut().clear();
            if let Some(e) = &self.engines {
                e.borrow_mut().iter_mut().for_each(Renderer::clear_cache);
            }
        }
    }

    pub fn label(self: &Rc<Self>, content: impl Into<String>, size: f32) -> Label {
        Label {
            ts: Rc::clone(self),
            content: content.into(),
            size,
            color: None,
            weight: Weight::Regular,
            wrap: false,
            line_height: 1.3,
            lines: Vec::new(),
        }
    }

    fn render(&self, lines: &[String], px: f32, line_px: f32, weight: Weight, color: Color) -> Option<Rc<Rendered>> {
        let engines = self.engines.as_ref()?;
        let rgba = color.into_rgba8();
        let key = Key { lines: lines.to_vec(), size: px.to_bits(), line_height: line_px.to_bits(), weight, color: rgba };
        if let Some(r) = self.images.borrow().get(&key) {
            return Some(Rc::clone(r));
        }
        let cov = engines.borrow_mut()[weight as usize].render_lines(lines, px, line_px);
        if cov.width == 0 || cov.height == 0 {
            return None;
        }
        let pixels = cov.to_rgba([rgba[0], rgba[1], rgba[2]], color.a);
        let r = Rc::new(Rendered {
            handle: Handle::from_rgba(cov.width, cov.height, pixels),
            width: cov.width,
            height: cov.height,
            origin_x: cov.origin_x,
            origin_y: cov.origin_y,
        });
        let mut images = self.images.borrow_mut();
        if images.len() > 4096 {
            images.clear(); // chữ thông báo luôn mới, đừng để bộ nhớ đệm phình mãi
        }
        images.insert(key, Rc::clone(&r));
        Some(r)
    }
}

/// Một đoạn chữ. Không đặt màu thì lấy màu chữ của widget cha (ví dụ nút đổi màu khi rê chuột).
pub struct Label {
    ts: Ts,
    content: String,
    size: f32,
    color: Option<Color>,
    weight: Weight,
    wrap: bool,
    line_height: f32,
    /// Các dòng sau khi ngắt, tính lúc layout và dùng lại lúc vẽ.
    lines: Vec<String>,
}

impl Label {
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn medium(mut self) -> Self {
        self.weight = Weight::Medium;
        self
    }

    pub fn bold(mut self) -> Self {
        self.weight = Weight::Bold;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    /// Tự xuống dòng theo bề rộng có sẵn.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }

    /// Khoảng cách giữa hai dòng, tính theo cỡ chữ (mặc định 1.3).
    pub fn line_height(mut self, factor: f32) -> Self {
        self.line_height = factor;
        self
    }

    /// Cỡ chữ và chiều cao dòng tính bằng điểm ảnh thật của màn hình.
    fn physical(&self) -> (f32, f32) {
        let px = self.size * self.ts.scale.get();
        (px, (px * self.line_height).round())
    }
}

impl<Message, Theme, R> Widget<Message, Theme, R> for Label
where
    R: img::Renderer<Handle = Handle>,
{
    fn size(&self) -> Size<Length> {
        Size::new(if self.wrap { Length::Fill } else { Length::Shrink }, Length::Shrink)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &R, limits: &layout::Limits) -> layout::Node {
        let ts = Rc::clone(&self.ts);
        let Some(engines) = &ts.engines else { return layout::Node::new(Size::ZERO) };
        let scale = ts.scale.get();
        let (px, line_px) = self.physical();
        let mut engines = engines.borrow_mut();
        let eng = &mut engines[self.weight as usize];
        let max_w = limits.max().width * scale;
        self.lines = if self.wrap && max_w.is_finite() {
            eng.wrap(&self.content, px, max_w)
        } else {
            self.content.split('\n').map(String::from).collect()
        };
        let width = self.lines.iter().map(|l| eng.measure(l, px)).fold(0.0, f32::max) / scale;
        let height = line_px * self.lines.len() as f32 / scale;
        let w_len = if self.wrap { Length::Fill } else { Length::Shrink };
        layout::Node::new(limits.resolve(w_len, Length::Shrink, Size::new(width.ceil(), height)))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut R,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let color = self.color.unwrap_or(style.text_color);
        let scale = self.ts.scale.get();
        let (px, line_px) = self.physical();
        let Some(r) = self.ts.render(&self.lines, px, line_px, self.weight, color) else { return };
        let b = layout.bounds();
        // Đặt ảnh đúng lưới điểm ảnh thật để chữ không bị nội suy mờ.
        let x = ((b.x * scale).round() + r.origin_x as f32) / scale;
        let y = ((b.y * scale).round() + r.origin_y as f32) / scale;
        let bounds = Rectangle { x, y, width: r.width as f32 / scale, height: r.height as f32 / scale };
        renderer.draw_image(
            img::Image::new(r.handle.clone()).filter_method(FilterMethod::Nearest).snap(true),
            bounds,
            bounds,
        );
    }
}

impl<'a, Message: 'a> From<Label> for Element<'a, Message> {
    fn from(l: Label) -> Self {
        if l.ts.is_active() {
            return Element::new(l);
        }
        // Máy chưa có font: dùng chữ của iced (cosmic-text).
        let font = match l.weight {
            Weight::Regular => theme::FONT,
            Weight::Medium => theme::FONT_MEDIUM,
            Weight::Bold => theme::FONT_BOLD,
        };
        let mut t = text(l.content).size(l.size).font(font).line_height(l.line_height);
        if let Some(c) = l.color {
            t = t.color(c);
        }
        if !l.wrap {
            t = t.wrapping(text::Wrapping::None);
        }
        t.into()
    }
}
