//! Bảng màu "Materia Manjaro" lấy từ cấu hình Ghostty (`~/.config/ghostty/config`),
//! font RobotoMono Nerd Font, và các style dùng chung của shell.

use iced::border::Radius;
use iced::gradient::Linear;
use iced::theme::Palette;
use iced::widget::{button, container};
use iced::{Background, Border, Color, Font, Gradient, Radians, Shadow, Theme, Vector, font};

pub const PAGE: Color = Color::from_rgb8(0x1d, 0x1d, 0x1d);
pub const BG: Color = Color::from_rgb8(0x28, 0x28, 0x28);
pub const RAISE: Color = Color::from_rgb8(0x30, 0x30, 0x30);
pub const HOVER: Color = Color::from_rgb8(0x38, 0x38, 0x38);
pub const LINE: Color = Color::from_rgb8(0x3a, 0x3a, 0x3a);
pub const LINE_STRONG: Color = Color::from_rgb8(0x4a, 0x4a, 0x4a);
pub const FG: Color = Color::from_rgb8(0xed, 0xf0, 0xf5);
pub const FG_2: Color = Color::from_rgb8(0xc8, 0xcd, 0xd4);
pub const MUTED: Color = Color::from_rgb8(0xa0, 0xaa, 0xab);
pub const FAINT: Color = Color::from_rgb8(0x7f, 0x8c, 0x8d);
pub const ACCENT: Color = Color::from_rgb8(0x41, 0xc7, 0x7c);
pub const ON_ACCENT: Color = PAGE;
pub const RED: Color = Color::from_rgb8(0xe6, 0x4e, 0x42);
pub const ORANGE: Color = Color::from_rgb8(0xf9, 0x99, 0x48);
pub const YELLOW: Color = Color::from_rgb8(0xf9, 0xa5, 0x5b);
pub const PURPLE: Color = Color::from_rgb8(0x90, 0x59, 0xc8);
pub const BLUE: Color = Color::from_rgb8(0x47, 0x85, 0xeb);
const WALL_A: Color = Color::from_rgb8(0x2e, 0x36, 0x31);
const WALL_B: Color = Color::from_rgb8(0x1b, 0x1c, 0x1b);

/// Font giống Ghostty. Bản "Propo" cho biểu tượng Nerd Font có độ rộng thật,
/// không đè lên chữ bên cạnh. Nếu máy chưa cài, cosmic-text tự rơi về font khác.
pub const FONT: Font = Font::with_name("RobotoMono Nerd Font Propo");
pub const FONT_MEDIUM: Font = Font { weight: font::Weight::Medium, ..FONT };
pub const FONT_BOLD: Font = Font { weight: font::Weight::Bold, ..FONT };

pub fn theme() -> Theme {
    Theme::custom(
        "Materia Manjaro",
        Palette { background: BG, text: FG, primary: ACCENT, success: ACCENT, warning: YELLOW, danger: RED },
    )
}

fn shadow() -> Shadow {
    Shadow { color: Color::from_rgba8(0, 0, 0, 0.35), offset: Vector::new(0.0, 6.0), blur_radius: 18.0 }
}

/// Hình nền desktop: dải màu tối, hơi ngả xanh lá.
pub fn wallpaper(_: &Theme) -> container::Style {
    let g = Linear::new(Radians(2.4)).add_stop(0.0, WALL_A).add_stop(1.0, WALL_B);
    container::Style { background: Some(Background::Gradient(Gradient::Linear(g))), ..Default::default() }
}

pub fn bar(_: &Theme) -> container::Style {
    container::Style { background: Some(PAGE.into()), text_color: Some(FG), ..Default::default() }
}

/// Nền một màu, bo góc.
pub fn fill(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color.into()),
        border: Border { radius: radius.into(), ..Default::default() },
        ..Default::default()
    }
}

/// Nền một màu, có viền và bóng đổ (thông báo, menu, khung trống).
pub fn panel(bg: Color, line: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        text_color: Some(FG),
        border: Border { color: line, width: 1.0, radius: 8.0.into() },
        shadow: shadow(),
        ..Default::default()
    }
}

/// Khung một ô ở Desktop 2. Ô đang chọn có viền xanh lá.
pub fn tile(focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(BG.into()),
        text_color: Some(FG),
        border: Border {
            color: if focused { ACCENT } else { LINE },
            width: if focused { 1.5 } else { 1.0 },
            radius: 8.0.into(),
        },
        shadow: shadow(),
        ..Default::default()
    }
}

/// Thanh tiêu đề của một ô: bo hai góc trên cho khớp khung.
pub fn title_bar(_: &Theme) -> container::Style {
    container::Style {
        background: Some(RAISE.into()),
        border: Border {
            radius: Radius { top_left: 7.0, top_right: 7.0, bottom_right: 0.0, bottom_left: 0.0 },
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    /// Nút chọn Desktop 1/2 trên thanh bar.
    Desk,
    /// Tab cửa sổ, trên thanh bar hoặc trong một ô.
    Tab,
    /// Nút biểu tượng nhỏ.
    Icon,
    /// Dòng trong menu mở cửa sổ.
    Menu,
}

pub fn pill(kind: Pill, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (bg, fg) = match (kind, active) {
            (Pill::Desk, true) => (Some(ACCENT), ON_ACCENT),
            (Pill::Tab, true) => (Some(RAISE), FG),
            (Pill::Icon, true) => (Some(HOVER), FG),
            (Pill::Menu, _) => (hovered.then_some(HOVER), FG),
            _ if hovered => (Some(HOVER), FG),
            _ => (None, MUTED),
        };
        button::Style {
            background: bg.map(Background::Color),
            text_color: fg,
            border: Border { radius: 5.0.into(), ..Default::default() },
            ..Default::default()
        }
    }
}
