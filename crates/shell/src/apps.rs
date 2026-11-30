//! Các app giả dùng trong chế độ xem trước. Trên máy thật, đây sẽ là cửa sổ app thật do compositor vẽ.

use iced::alignment::Horizontal;
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Color, Element, Length};

use crate::Message;
use crate::theme::{
    ACCENT, BLUE, FAINT, FG, FG_2, LINE, MUTED, ON_ACCENT, ORANGE, PAGE, PURPLE, RAISE, RED, YELLOW, fill,
};
use crate::typeset::Ts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Browser,
    Terminal,
    Editor,
    Files,
    Notes,
    Music,
    Chat,
}

impl App {
    pub const ALL: [App; 7] = [App::Browser, App::Terminal, App::Editor, App::Files, App::Notes, App::Music, App::Chat];

    pub fn name(self) -> &'static str {
        match self {
            App::Browser => "Trình duyệt",
            App::Terminal => "Terminal",
            App::Editor => "Editor",
            App::Files => "Tệp",
            App::Notes => "Ghi chú",
            App::Music => "Nhạc",
            App::Chat => "Chat",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            App::Browser => "Wayland – ArchWiki",
            App::Terminal => "Terminal",
            App::Editor => "layout.rs",
            App::Files => "Tệp",
            App::Notes => "Ý tưởng desktop",
            App::Music => "Nhạc",
            App::Chat => "Nhóm dev",
        }
    }

    /// Biểu tượng Nerd Font (có sẵn trong RobotoMono Nerd Font).
    pub fn glyph(self) -> &'static str {
        match self {
            App::Browser => "\u{f0ac}",
            App::Terminal => "\u{f120}",
            App::Editor => "\u{f121}",
            App::Files => "\u{f07b}",
            App::Notes => "\u{f249}",
            App::Music => "\u{f001}",
            App::Chat => "\u{f086}",
        }
    }

    pub fn color(self) -> Color {
        match self {
            App::Browser => BLUE,
            App::Terminal => ACCENT,
            App::Editor => PURPLE,
            App::Files => YELLOW,
            App::Notes => ORANGE,
            App::Music => RED,
            App::Chat => ACCENT,
        }
    }

    /// Nội dung giả của cửa sổ.
    pub fn content(self, ts: &Ts) -> Element<'static, Message> {
        let body: Element<'static, Message> = match self {
            App::Browser => browser(ts),
            App::Terminal => terminal(ts),
            App::Editor => editor(ts),
            App::Files => files(ts),
            App::Notes => notes(ts),
            App::Music => music(ts),
            App::Chat => chat(ts),
        };
        container(body).width(Length::Fill).height(Length::Fill).clip(true).into()
    }
}

fn seg(ts: &Ts, s: &str, color: Color) -> Element<'static, Message> {
    ts.label(s, 13.0).color(color).into()
}

fn bar_block(w: f32, color: Color) -> Element<'static, Message> {
    container(Space::new()).width(Length::FillPortion((w * 100.0) as u16)).height(7).style(fill(color, 4.0)).into()
}

fn skeleton(fraction: f32) -> Element<'static, Message> {
    row![bar_block(fraction, LINE), Space::new().width(Length::FillPortion(((1.0 - fraction) * 100.0) as u16))].into()
}

fn browser(ts: &Ts) -> Element<'static, Message> {
    let url = container(row![seg(ts, "\u{f023}", FAINT), seg(ts, "wiki.archlinux.org/title/Wayland", MUTED)].spacing(8))
        .padding([5, 10])
        .width(Length::Fill)
        .style(fill(PAGE, 6.0));
    let doc = column![
        ts.label("Wayland", 20.0).bold(),
        ts.label("Wayland là giao thức hiển thị. Ở Wayland, compositor vừa quản lý cửa sổ vừa là máy chủ hiển thị.", 13.0)
            .color(FG_2)
            .line_height(1.55)
            .wrap(),
        container(Space::new()).width(Length::Fill).height(96).style(fill(RAISE, 6.0)),
        ts.label("Vài compositor phổ biến: niri, Sway, Hyprland, KWin, Mutter, cosmic-comp.", 13.0)
            .color(FG_2)
            .line_height(1.55)
            .wrap(),
        skeleton(0.92),
        skeleton(0.84),
        skeleton(0.58),
    ]
    .spacing(10)
    .max_width(700);
    column![url, container(doc).padding([6, 22]).center_x(Length::Fill)].spacing(6).padding(8).into()
}

fn prompt(ts: &Ts, cmd: &str) -> Element<'static, Message> {
    row![ts.label("~/dev/shell", 13.0).color(ACCENT).medium(), seg(ts, " ❯ ", ACCENT), seg(ts, cmd, FG)].into()
}

fn terminal(ts: &Ts) -> Element<'static, Message> {
    column![
        prompt(ts, "cargo build --release"),
        seg(ts, "   Compiling shell v0.1.0 (~/dev/shell)", FAINT),
        seg(ts, "    Finished `release` profile [optimized] in 41.2s", FAINT),
        prompt(ts, "niri msg focused-window"),
        seg(ts, "Window ID 12: (focused)", FG),
        seg(ts, "  Title: \"layout.rs\"", FG),
        seg(ts, "  App ID: \"editor\"", FG),
        prompt(ts, "█"),
    ]
    .spacing(2)
    .padding([10, 12])
    .into()
}

#[derive(Clone, Copy)]
enum K {
    Plain,
    Key,
    Type,
    Comment,
}

const CODE: &[&[(&str, K)]] = &[
    &[("/// Chia ô theo cạnh dài hơn", K::Comment)],
    &[("fn", K::Key), (" split_dir(r: ", K::Plain), ("Rect", K::Type), (") -> ", K::Plain), ("Dir", K::Type), (" {", K::Plain)],
    &[
        ("    ", K::Plain),
        ("if", K::Key),
        (" r.w >= r.h { ", K::Plain),
        ("Dir", K::Type),
        ("::Row } ", K::Plain),
        ("else", K::Key),
        (" { ", K::Plain),
        ("Dir", K::Type),
        ("::Col }", K::Plain),
    ],
    &[("}", K::Plain)],
    &[],
    &[
        ("fn", K::Key),
        (" insert(tree: &", K::Plain),
        ("mut", K::Key),
        (" ", K::Plain),
        ("Tree", K::Type),
        (", win: ", K::Plain),
        ("WinId", K::Type),
        (") {", K::Plain),
    ],
    &[("    ", K::Plain), ("let", K::Key), (" target = tree.focused();", K::Plain)],
    &[("    ", K::Plain), ("match", K::Key), (" tree.try_split(target, win) {", K::Plain)],
    &[("        ", K::Plain), ("Ok", K::Type), ("(_) => {}", K::Plain)],
    &[
        ("        ", K::Plain),
        ("Err", K::Type),
        ("(", K::Plain),
        ("TooSmall", K::Type),
        (") => tree.add_tab(target, win),", K::Plain),
    ],
    &[("    }", K::Plain)],
    &[("}", K::Plain)],
];

fn editor(ts: &Ts) -> Element<'static, Message> {
    let gutter =
        column((1..=CODE.len()).map(|n| seg(ts, &n.to_string(), FAINT))).align_x(Alignment::End).spacing(3);
    let code = column(CODE.iter().map(|line| {
        if line.is_empty() {
            return seg(ts, " ", FG_2);
        }
        row(line.iter().map(|&(s, k)| {
            let l = ts.label(s, 13.0);
            match k {
                K::Plain => l.color(FG_2),
                K::Key => l.color(ACCENT).medium(),
                K::Type => l.color(BLUE),
                K::Comment => l.color(FAINT),
            }
            .into()
        }))
        .into()
    }))
    .spacing(3);
    row![gutter, code].spacing(14).padding([10, 12]).into()
}

fn files(ts: &Ts) -> Element<'static, Message> {
    let items = ["Tài liệu", "Tải về", "Ảnh", "Nhạc", "Video", "dev", ".config", "dotfiles"].map(|name| {
        column![ts.label("\u{f07b}", 30.0).color(YELLOW).line_height(1.1), ts.label(name, 12.0).color(FG_2)]
            .spacing(6)
            .align_x(Alignment::Center)
            .width(92)
            .padding(8)
            .into()
    });
    row(items).spacing(6).padding(12).wrap().into()
}

fn notes(ts: &Ts) -> Element<'static, Message> {
    column![
        ts.label("Ý tưởng desktop", 17.0).bold(),
        seg(ts, "•  Desktop 1: mọi cửa sổ toàn màn hình, chuyển bằng tab trên thanh bar.", FG_2),
        seg(ts, "•  Desktop 2: vùng cố định, tự chia thông minh, kéo tỉ lệ thoải mái.", FG_2),
        seg(ts, "•  Phím: Super+1, Super+2, Super+W.", FG_2),
        Space::new().height(6),
        ts.label("Thử chữ có dấu: Nguyễn, Quỳnh, Thuở, Ưỡng, Ếch, Đặng.", 18.0).color(FG),
    ]
    .spacing(6)
    .padding([14, 22])
    .into()
}

fn music(ts: &Ts) -> Element<'static, Message> {
    let eq = container(ts.label("▂ ▅ ▃ ▇ ▄ ▆ ▂\n▅ ▇ ▆ █ ▇ █ ▄\n█ █ █ █ █ █ █", 18.0).color(ACCENT).line_height(1.05))
        .padding([10, 12])
        .style(fill(RAISE, 6.0));
    let tracks = column(
        [("Mưa đầu mùa", "3:41", true), ("Phố đêm", "4:05", false), ("Ga cuối", "3:18", false), ("Gió bấc", "2:57", false)]
            .map(|(name, time, on)| {
                let title = ts.label(name, 13.0).color(if on { FG } else { FG_2 });
                let line = row![
                    seg(ts, if on { "▶ " } else { "  " }, ACCENT),
                    if on { title.medium() } else { title },
                    Space::new().width(Length::Fill),
                    seg(ts, time, MUTED),
                ];
                let c = container(line).padding([5, 8]).width(Length::Fill);
                if on { c.style(fill(RAISE, 5.0)).into() } else { c.into() }
            }),
    )
    .spacing(2)
    .width(Length::Fill);
    row![eq, tracks].spacing(18).padding(16).into()
}

fn bubble(ts: &Ts, s: &str, me: bool) -> Element<'static, Message> {
    let b = container(ts.label(s, 13.0).color(if me { ON_ACCENT } else { FG_2 }))
        .padding([7, 11])
        .max_width(420)
        .style(fill(if me { ACCENT } else { RAISE }, 8.0));
    container(b).width(Length::Fill).align_x(if me { Horizontal::Right } else { Horizontal::Left }).into()
}

fn chat(ts: &Ts) -> Element<'static, Message> {
    column![
        bubble(ts, "Build ISO xong chưa?", false),
        bubble(ts, "Đang chạy trên CI, khoảng 12 phút nữa.", true),
        bubble(ts, "Nhớ thử gõ tiếng Việt bằng fcitx5 trong shell mới nhé.", false),
        bubble(ts, "Ok, để mình thêm vào danh sách test.", true),
    ]
    .spacing(8)
    .padding(14)
    .into()
}
