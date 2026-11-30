//! Shell desktop: thanh bar + hai desktop.
//!
//! - Desktop 1: mọi cửa sổ toàn màn hình, chuyển bằng tab trên thanh bar.
//! - Desktop 2: một vùng cố định tự chia ô cho cửa sổ mới, kéo khe để đổi tỉ lệ.
//!
//! Hiện shell chạy ở **chế độ xem trước**: một cửa sổ bình thường, cửa sổ app là giả lập.
//! Chạy được trên macOS lẫn Linux. Bước sau là chế độ thật trên niri: thanh bar thành
//! layer-shell, danh sách cửa sổ lấy qua niri IPC (xem README).

mod apps;
mod theme;
mod typeset;
mod view;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::{Event, Point, Size, Subscription, Task, event, mouse, window};
use layout::{Dir, Direction, NodeId, Placement, Policy, Rect, Tabs, TileTree, WinId};

use apps::App;
use typeset::{Ts, Typesetter};

/// Chiều cao thanh bar, kể cả đường kẻ 1 px bên dưới.
pub const BAR: f32 = 34.0;
/// Lề quanh vùng chia ô của Desktop 2.
pub const OUT: f32 = 8.0;
const TOAST_FOR: Duration = Duration::from_millis(2800);

pub fn main() -> iced::Result {
    iced::application(Shell::new, Shell::update, Shell::view)
        .title("Shell – xem trước")
        .theme(|_: &Shell| theme::theme())
        .subscription(Shell::subscription)
        .default_font(theme::FONT)
        .window_size((1280.0, 800.0))
        .run()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desk {
    One,
    Two,
}

pub struct Win {
    pub app: App,
    pub title: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub split: NodeId,
    pub index: usize,
    pub dir: Dir,
}

pub struct Shell {
    pub desk: Desk,
    pub tabs: Tabs,
    pub tree: TileTree,
    pub policy: Policy,
    pub wins: BTreeMap<WinId, Win>,
    next_win: WinId,
    size: Size,
    pub drag: Option<Drag>,
    pub hover_divider: Option<(NodeId, usize)>,
    pub menu_open: bool,
    pub toast: Option<(String, Instant)>,
    pub clock: String,
    /// Bộ vẽ chữ dùng chung cho mọi chữ trong shell.
    pub ts: Ts,
}

#[derive(Clone, Debug)]
pub enum Message {
    SetDesk(Desk),
    Open(App),
    OpenNext,
    Close(WinId),
    CloseFocused,
    /// Chuyển cửa sổ sang desktop kia.
    Move(WinId),
    MoveFocused,
    Activate(WinId),
    FocusLeaf(NodeId),
    Arrow(Direction),
    Equalize,
    TogglePolicy,
    ToggleMenu,
    CloseMenu,
    DividerEnter(NodeId, usize),
    DividerExit,
    DragStart(NodeId, usize, Dir),
    CursorMoved(Point),
    DragEnd,
    EqualizePair(NodeId, usize),
    Resized(Size),
    /// Tỉ lệ màn hình (1 với màn thường, 2 với Retina), để render chữ đúng độ phân giải thật.
    Scale(f32),
    Tick,
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

impl Shell {
    fn new() -> (Self, Task<Message>) {
        let scale = window::oldest().and_then(window::scale_factor).map(Message::Scale);
        (Self::seeded(), scale)
    }

    fn seeded() -> Self {
        let mut s = Shell {
            desk: Desk::Two,
            tabs: Tabs::new(),
            tree: TileTree::default(),
            policy: Policy::Smart,
            wins: BTreeMap::new(),
            next_win: 1,
            size: Size::new(1280.0, 800.0),
            drag: None,
            hover_divider: None,
            menu_open: false,
            toast: None,
            clock: clock(),
            ts: Typesetter::new(),
        };
        if !s.ts.is_active() {
            eprintln!("Không tìm thấy RobotoMono Nerd Font Propo, dùng chữ mặc định của iced.");
        }
        // Dữ liệu mẫu giống bản mô phỏng web.
        let first = s.new_win(App::Browser);
        s.tabs.add(first);
        for app in [App::Notes, App::Music] {
            let id = s.new_win(app);
            s.tabs.add(id);
        }
        s.tabs.activate(first);

        let area = s.area();
        let mut term = None;
        for app in [App::Editor, App::Terminal, App::Files] {
            let id = s.new_win(app);
            if app == App::Terminal {
                term = Some(id);
            }
            s.tree.insert(id, Policy::Smart, area);
        }
        // Cột trái chiếm 58%, để thấy tỉ lệ đã kéo.
        if let Some(d) = s.tree.layout(area).dividers.first().copied() {
            let gap = s.tree.params.gap;
            s.tree.drag_divider(d.split, d.index, area.x + (area.w - gap) * 0.58 + gap / 2.0, area);
        }
        if let Some(t) = term {
            s.tree.focus_window(t);
        }
        s
    }

    /// Vùng chia ô của Desktop 2, cùng toạ độ với con trỏ chuột trong cửa sổ.
    pub fn area(&self) -> Rect {
        Rect::new(OUT, BAR + OUT, self.size.width - 2.0 * OUT, self.size.height - BAR - 2.0 * OUT)
    }

    fn new_win(&mut self, app: App) -> WinId {
        let id = self.next_win;
        self.next_win += 1;
        let same = self.wins.values().filter(|w| w.app == app).count();
        let title = if same == 0 { app.title().to_string() } else { format!("{} {}", app.title(), same + 1) };
        self.wins.insert(id, Win { app, title });
        id
    }

    fn name(&self, id: WinId) -> String {
        self.wins.get(&id).map_or_else(String::new, |w| format!("“{}”", w.title))
    }

    pub fn focused_win(&self) -> Option<WinId> {
        match self.desk {
            Desk::One => self.tabs.active(),
            Desk::Two => self.tree.focused_window(),
        }
    }

    fn insert_d2(&mut self, id: WinId) -> String {
        let placement = self.tree.insert(id, self.policy, self.area());
        match placement {
            Placement::First => format!("Mở {}, chiếm cả vùng", self.name(id)),
            Placement::Split { beside, dir, fallback } => format!(
                "{}{} vào bên {} {}",
                if fallback { "Ô đang chọn đã nhỏ. " } else { "" },
                self.name(id),
                if dir == Dir::Row { "phải" } else { "dưới" },
                self.name(beside),
            ),
            Placement::Tab { with } => format!("Hết chỗ chia: {} thành tab cạnh {}", self.name(id), self.name(with)),
        }
    }

    fn toast(&mut self, msg: String) {
        self.toast = Some((msg, Instant::now()));
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SetDesk(d) => {
                self.desk = d;
                self.menu_open = false;
            }
            Message::Open(app) => {
                let id = self.new_win(app);
                let note = match self.desk {
                    Desk::One => {
                        self.tabs.add(id);
                        format!("Mở {} toàn màn hình", self.name(id))
                    }
                    Desk::Two => self.insert_d2(id),
                };
                self.menu_open = false;
                self.toast(note);
            }
            Message::OpenNext => {
                let app = App::ALL
                    .into_iter()
                    .find(|a| !self.wins.values().any(|w| w.app == *a))
                    .unwrap_or(App::ALL[self.next_win as usize % App::ALL.len()]);
                return self.update(Message::Open(app));
            }
            Message::Close(id) => {
                let name = self.name(id);
                if !self.tabs.remove(id) {
                    self.tree.remove(id);
                }
                self.wins.remove(&id);
                self.toast(format!("Đóng {name}"));
            }
            Message::CloseFocused => {
                if let Some(id) = self.focused_win() {
                    return self.update(Message::Close(id));
                }
            }
            Message::Move(id) => {
                if self.tabs.remove(id) {
                    self.insert_d2(id);
                    self.toast(format!("Chuyển {} sang Desktop 2", self.name(id)));
                } else if self.tree.remove(id) {
                    self.tabs.add(id);
                    self.toast(format!("Chuyển {} sang Desktop 1, toàn màn hình", self.name(id)));
                }
            }
            Message::MoveFocused => {
                if let Some(id) = self.focused_win() {
                    return self.update(Message::Move(id));
                }
            }
            Message::Activate(id) => {
                if !self.tabs.activate(id) {
                    self.tree.focus_window(id);
                }
            }
            Message::FocusLeaf(id) => {
                self.tree.focus_leaf(id);
            }
            Message::Arrow(dir) => match (self.desk, dir) {
                (Desk::One, Direction::Left) => self.tabs.cycle(-1),
                (Desk::One, Direction::Right) => self.tabs.cycle(1),
                (Desk::One, _) => {}
                (Desk::Two, _) => {
                    let area = self.area();
                    self.tree.focus_dir(dir, area);
                }
            },
            Message::Equalize => {
                self.tree.equalize();
                self.toast("Đã chia đều các ô ở Desktop 2".into());
            }
            Message::TogglePolicy => {
                self.policy = match self.policy {
                    Policy::Smart => Policy::MasterStack,
                    Policy::MasterStack => Policy::Smart,
                };
                self.toast(match self.policy {
                    Policy::Smart => "Kiểu chia: thông minh (theo cạnh dài)".into(),
                    Policy::MasterStack => "Kiểu chia: cột chính + phụ".into(),
                });
            }
            Message::ToggleMenu => self.menu_open = !self.menu_open,
            Message::CloseMenu => self.menu_open = false,
            Message::DividerEnter(split, index) => self.hover_divider = Some((split, index)),
            Message::DividerExit => self.hover_divider = None,
            Message::DragStart(split, index, dir) => self.drag = Some(Drag { split, index, dir }),
            Message::CursorMoved(p) => {
                if let Some(d) = self.drag {
                    let pos = match d.dir {
                        Dir::Row => p.x,
                        Dir::Col => p.y,
                    };
                    let area = self.area();
                    self.tree.drag_divider(d.split, d.index, pos, area);
                }
            }
            Message::DragEnd => self.drag = None,
            Message::EqualizePair(split, index) => {
                self.tree.equalize_pair(split, index);
                self.toast("Chia đều hai ô".into());
            }
            Message::Resized(size) => self.size = size,
            Message::Scale(scale) => self.ts.set_scale(scale),
            Message::Tick => {
                self.clock = clock();
                if self.toast.as_ref().is_some_and(|(_, at)| at.elapsed() > TOAST_FOR) {
                    self.toast = None;
                }
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let tick = if self.toast.is_some() { Duration::from_millis(400) } else { Duration::from_secs(15) };
        let mut subs = vec![
            event::listen_with(on_event),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
            iced::time::every(tick).map(|_| Message::Tick),
        ];
        // Chỉ nghe chuột khi đang kéo khe, để khỏi vẽ lại mỗi lần di chuột.
        if self.drag.is_some() {
            subs.push(event::listen_with(on_drag));
        }
        Subscription::batch(subs)
    }
}

/// Phím tắt và đổi tỉ lệ màn hình. Trong chế độ xem trước dùng phím trơn; trên máy thật sẽ đi kèm Super.
fn on_event(event: Event, status: event::Status, _: window::Id) -> Option<Message> {
    let (key, modifiers) = match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => (key, modifiers),
        Event::Window(window::Event::Rescaled(scale)) => return Some(Message::Scale(scale)),
        _ => return None,
    };
    if status == event::Status::Captured || modifiers.command() || modifiers.control() || modifiers.alt() {
        return None;
    }
    match key.as_ref() {
        Key::Character("1") => Some(Message::SetDesk(Desk::One)),
        Key::Character("2") => Some(Message::SetDesk(Desk::Two)),
        Key::Character("n" | "N") => Some(Message::OpenNext),
        Key::Character("w" | "W") => Some(Message::CloseFocused),
        Key::Character("m" | "M") => Some(Message::MoveFocused),
        Key::Character("r" | "R") => Some(Message::Equalize),
        Key::Character("p" | "P") => Some(Message::TogglePolicy),
        Key::Named(Named::ArrowLeft) => Some(Message::Arrow(Direction::Left)),
        Key::Named(Named::ArrowRight) => Some(Message::Arrow(Direction::Right)),
        Key::Named(Named::ArrowUp) => Some(Message::Arrow(Direction::Up)),
        Key::Named(Named::ArrowDown) => Some(Message::Arrow(Direction::Down)),
        Key::Named(Named::Escape) => Some(Message::CloseMenu),
        _ => None,
    }
}

fn on_drag(event: Event, _: event::Status, _: window::Id) -> Option<Message> {
    match event {
        Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::CursorMoved(position)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::DragEnd),
        _ => None,
    }
}
