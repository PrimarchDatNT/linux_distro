//! Vẽ thanh bar, hai desktop và các lớp phủ (menu, thông báo).
//! Mọi chữ đi qua `typeset::Label`, render bằng `textrender` theo kiểu mặc định của distro.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Space, button, center, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, mouse};
use layout::{Dir, Leaf, Node, NodeId, WinId};

use crate::apps::App;
use crate::theme::{
    ACCENT, BG, HOVER, LINE, LINE_STRONG, MUTED, Pill, RAISE, bar, fill, panel, pill, tile, title_bar, wallpaper,
};
use crate::{BAR, Desk, Message, OUT, Shell};

const ICON_FULL: &str = "\u{f2d0}";
const ICON_SPLIT: &str = "\u{f0db}";
const ICON_CLOSE: &str = "\u{f00d}";

fn hairline() -> Element<'static, Message> {
    container(Space::new()).width(Length::Fill).height(1).style(fill(LINE, 0.0)).into()
}

impl Shell {
    fn glyph(&self, app: App) -> Element<'static, Message> {
        self.ts.label(app.glyph(), 13.0).color(app.color()).into()
    }

    fn icon_button(&self, icon: &str, message: Message) -> Element<'static, Message> {
        button(self.ts.label(icon, 12.0)).padding([3, 6]).style(pill(Pill::Icon, false)).on_press(message).into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let desktop = match self.desk {
            Desk::One => self.desk_one(),
            Desk::Two => self.desk_two(),
        };
        let mut layers: Vec<Element<'_, Message>> =
            vec![container(desktop).width(Length::Fill).height(Length::Fill).style(wallpaper).into()];
        if self.menu_open {
            layers.push(self.menu());
        }
        if let Some((msg, _)) = &self.toast {
            layers.push(self.toast_view(msg));
        }
        column![self.bar(), hairline(), stack(layers).width(Length::Fill).height(Length::Fill)].into()
    }

    // ----- thanh bar -----

    fn bar(&self) -> Element<'_, Message> {
        let desks = row![self.desk_button(Desk::One), self.desk_button(Desk::Two)].spacing(3);
        let tabs = row(self.bar_tabs().into_iter().map(|(w, on)| self.bar_tab(w, on))).spacing(2);
        let right = row![
            button(self.ts.label("+", 16.0).line_height(1.0))
                .padding([3, 8])
                .style(pill(Pill::Icon, self.menu_open))
                .on_press(Message::ToggleMenu),
            self.ts.label(self.clock.clone(), 12.0).color(MUTED),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        container(
            row![desks, container(tabs).width(Length::Fill).clip(true), right]
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding([0, 8])
        .height(BAR - 1.0)
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .style(bar)
        .into()
    }

    fn desk_button(&self, d: Desk) -> Element<'_, Message> {
        let (icon, label, count) = match d {
            Desk::One => (ICON_FULL, "1", self.tabs.len()),
            Desk::Two => (ICON_SPLIT, "2", self.tree.len()),
        };
        button(
            row![self.ts.label(icon, 12.0), self.ts.label(label, 12.0).bold(), self.ts.label(count.to_string(), 10.0)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([4, 9])
        .style(pill(Pill::Desk, self.desk == d))
        .on_press(Message::SetDesk(d))
        .into()
    }

    /// Các tab trên thanh bar: cửa sổ của desktop đang xem, kèm cờ "đang mở".
    fn bar_tabs(&self) -> Vec<(WinId, bool)> {
        match self.desk {
            Desk::One => self.tabs.list().iter().map(|&w| (w, Some(w) == self.tabs.active())).collect(),
            Desk::Two => {
                let focused = self.tree.focused().map(|l| l.id);
                self.tree
                    .leaves()
                    .into_iter()
                    .flat_map(|l| l.wins.iter().map(move |&w| (w, Some(l.id) == focused && l.active == w)))
                    .collect()
            }
        }
    }

    fn bar_tab(&self, id: WinId, on: bool) -> Element<'_, Message> {
        let Some(w) = self.wins.get(&id) else { return Space::new().into() };
        let label = row![
            self.glyph(w.app),
            container(self.ts.label(w.title.clone(), 12.0)).max_width(150).clip(true),
            button(self.ts.label(ICON_CLOSE, 10.0))
                .padding([2, 4])
                .style(pill(Pill::Icon, false))
                .on_press(Message::Close(id)),
        ]
        .spacing(7)
        .align_y(Alignment::Center);
        let underline: Element<'_, Message> = if on {
            container(Space::new()).width(Length::Fill).height(2).style(fill(ACCENT, 1.0)).into()
        } else {
            Space::new().height(2).into()
        };
        button(column![container(label).padding([2, 4]), underline].width(Length::Shrink))
            .padding([2, 4])
            .style(pill(Pill::Tab, on))
            .on_press(Message::Activate(id))
            .into()
    }

    // ----- Desktop 1 -----

    fn desk_one(&self) -> Element<'_, Message> {
        match self.tabs.active().and_then(|id| self.wins.get(&id)) {
            Some(w) => container(w.app.content(&self.ts))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(fill(BG, 0.0))
                .into(),
            None => self.empty_state(
                "Desktop 1 đang trống",
                "Mỗi cửa sổ mở ở đây sẽ chiếm cả màn hình. Bấm + trên thanh bar hoặc phím N.",
            ),
        }
    }

    // ----- Desktop 2 -----

    fn desk_two(&self) -> Element<'_, Message> {
        match self.tree.root() {
            Some(root) => container(self.node(root)).padding(OUT).width(Length::Fill).height(Length::Fill).into(),
            None => self.empty_state(
                "Desktop 2 đang trống",
                "Cửa sổ mở ở đây sẽ tự chia vùng màn hình. Bấm + trên thanh bar hoặc phím N.",
            ),
        }
    }

    /// Vẽ cây chia ô bằng row/column lồng nhau. Tỉ lệ dùng `FillPortion`, khe là phần tử
    /// rộng đúng `gap`, nên kích thước khớp với `TileTree::layout`.
    fn node<'a>(&'a self, n: &'a Node) -> Element<'a, Message> {
        match n {
            Node::Leaf(l) => self.tile(l),
            Node::Split(s) => {
                let sum: f32 = s.children.iter().map(Node::weight).sum();
                let mut items: Vec<Element<'a, Message>> = Vec::with_capacity(s.children.len() * 2);
                for (i, c) in s.children.iter().enumerate() {
                    let portion = ((c.weight() / sum) * 10_000.0).round().clamp(1.0, 60_000.0) as u16;
                    let child = container(self.node(c));
                    let child = match s.dir {
                        Dir::Row => child.width(Length::FillPortion(portion)).height(Length::Fill),
                        Dir::Col => child.height(Length::FillPortion(portion)).width(Length::Fill),
                    };
                    items.push(child.into());
                    if i + 1 < s.children.len() {
                        items.push(self.divider(s.id, i, s.dir));
                    }
                }
                match s.dir {
                    Dir::Row => row(items).width(Length::Fill).height(Length::Fill).into(),
                    Dir::Col => column(items).width(Length::Fill).height(Length::Fill).into(),
                }
            }
        }
    }

    fn divider(&self, split: NodeId, index: usize, dir: Dir) -> Element<'_, Message> {
        let active = self.drag.is_some_and(|d| d.split == split && d.index == index)
            || self.hover_divider == Some((split, index));
        let gap = self.tree.params.gap;
        let line: Element<'_, Message> = if active {
            let l = container(Space::new()).style(fill(ACCENT, 2.0));
            match dir {
                Dir::Row => l.width(3).height(Length::Fill).into(),
                Dir::Col => l.width(Length::Fill).height(3).into(),
            }
        } else {
            Space::new().into()
        };
        let (area, interaction) = match dir {
            Dir::Row => (
                container(line).width(gap).height(Length::Fill).padding([28, 0]).center_x(gap),
                mouse::Interaction::ResizingHorizontally,
            ),
            Dir::Col => (
                container(line).height(gap).width(Length::Fill).padding([0, 28]).center_y(gap),
                mouse::Interaction::ResizingVertically,
            ),
        };
        mouse_area(area)
            .on_press(Message::DragStart(split, index, dir))
            .on_double_click(Message::EqualizePair(split, index))
            .on_enter(Message::DividerEnter(split, index))
            .on_exit(Message::DividerExit)
            .interaction(interaction)
            .into()
    }

    fn tile<'a>(&'a self, l: &'a Leaf) -> Element<'a, Message> {
        let focused = self.tree.focused().map(|f| f.id) == Some(l.id);
        let many = l.wins.len() > 1;
        let tabs = row(l.wins.iter().filter_map(|&w| {
            let win = self.wins.get(&w)?;
            Some(
                button(
                    row![self.glyph(win.app), self.ts.label(win.title.clone(), 12.0)]
                        .spacing(7)
                        .align_y(Alignment::Center),
                )
                .padding([3, 8])
                .style(pill(Pill::Tab, many && w == l.active))
                .on_press(Message::Activate(w))
                .into(),
            )
        }))
        .spacing(2);
        let head = container(
            row![
                container(tabs).width(Length::Fill).clip(true),
                self.icon_button(ICON_FULL, Message::Move(l.active)),
                self.icon_button(ICON_CLOSE, Message::Close(l.active)),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([0, 6])
        .height(30)
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .style(title_bar);
        let body = match self.wins.get(&l.active) {
            Some(w) => w.app.content(&self.ts),
            None => Space::new().into(),
        };
        let frame = container(column![head, hairline(), body])
            .padding(1)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(tile(focused));
        mouse_area(frame).on_press(Message::FocusLeaf(l.id)).into()
    }

    // ----- lớp phủ -----

    fn menu(&self) -> Element<'_, Message> {
        let hint = if self.desk == Desk::One { "toàn màn hình" } else { "tự chia" };
        let title = format!("Mở trên Desktop {}", if self.desk == Desk::One { 1 } else { 2 });
        let items = App::ALL.into_iter().map(|app| {
            button(
                row![
                    self.glyph(app),
                    self.ts.label(app.name(), 13.0),
                    Space::new().width(Length::Fill),
                    self.ts.label(hint, 11.0).color(MUTED),
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 8])
            .style(pill(Pill::Menu, false))
            .on_press(Message::Open(app))
            .into()
        });
        let list = column![container(self.ts.label(title, 11.0).color(MUTED)).padding([6, 8])].extend(items).spacing(1);
        container(container(list).width(250).padding(4).style(panel(RAISE, LINE_STRONG)))
            .width(Length::Fill)
            .align_x(Horizontal::Right)
            .padding([4, 8])
            .into()
    }

    fn toast_view(&self, msg: &str) -> Element<'_, Message> {
        let dot = container(Space::new()).width(7).height(7).style(fill(ACCENT, 4.0));
        let body = container(row![dot, self.ts.label(msg, 13.0)].spacing(9).align_y(Alignment::Center))
            .padding([8, 14])
            .style(panel(HOVER, LINE_STRONG));
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Bottom)
            .padding(18)
            .into()
    }

    fn empty_state(&self, title: &str, body: &str) -> Element<'static, Message> {
        center(
            container(
                column![self.ts.label(title, 14.0).bold(), self.ts.label(body, 13.0).color(MUTED).wrap()]
                    .spacing(4)
                    .align_x(Alignment::Center),
            )
            .padding([18, 22])
            .max_width(380)
            .style(panel(RAISE, LINE)),
        )
        .into()
    }
}
