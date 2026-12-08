#![cfg(target_os = "linux")]
//! Ba desktop: Desktop 1 dùng `layout::Tabs` (mỗi cửa sổ toàn màn hình, chỉ hiện một),
//! Desktop 2 dùng `layout::TileTree` (tự chia ô), Desktop 3 dùng `layout::Floating` (cửa sổ tự
//! do, chồng lên nhau). Thêm một lớp nổi (`popups`, cũng là `layout::Floating`) cho hộp thoại và
//! cửa sổ cỡ cố định (như JetBrains Toolbox): hiện trên cả ba desktop, luôn ở trên cửa sổ của
//! desktop. File này chỉ giữ mô hình; việc đặt cửa sổ lên màn hình và báo kích thước cho app nằm ở
//! `Comp::arrange`.
//!
//! Mọi hàm nhận `usable`: vùng màn hình còn lại sau khi trừ chỗ thanh bar (và các bề mặt
//! layer-shell khác) giữ riêng.
//!
//! `Desks<W>` giữ cửa sổ kiểu `W` (cửa sổ thật của Smithay khi chạy); test dùng một kiểu đơn giản
//! nên chạy được mà không cần app Wayland nào.

use std::collections::{HashMap, HashSet};

use layout::{Direction, DropTarget, Floating, Geo, Policy, Rect, Switcher, Tabs, TileTree, WinId};
use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};

pub type Rectangle32 = Rectangle<i32, Logical>;

/// Mỗi lần đổi cỡ ô bằng phím (`Super+Ctrl+mũi tên`) dời khe chừng này phần chiều rộng / cao của
/// vùng Desktop 2.
const RESIZE_STEP: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desk {
    One,
    Two,
    Three,
}

impl Desk {
    pub fn number(self) -> u8 {
        match self {
            Desk::One => 1,
            Desk::Two => 2,
            Desk::Three => 3,
        }
    }

    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(Desk::One),
            2 => Some(Desk::Two),
            3 => Some(Desk::Three),
            _ => None,
        }
    }

    /// Desktop kế tiếp, xoay vòng 1 → 2 → 3 → 1.
    pub fn next(self) -> Self {
        match self {
            Desk::One => Desk::Two,
            Desk::Two => Desk::Three,
            Desk::Three => Desk::One,
        }
    }
}

pub struct Desks<W = Window> {
    pub desk: Desk,
    pub tabs: Tabs,
    pub tree: TileTree,
    pub floating: Floating,
    /// Lớp nổi: hộp thoại, cửa sổ cỡ cố định. Hiện trên mọi desktop, trên cùng.
    pub popups: Floating,
    /// Bàn phím đang ở lớp nổi (cửa sổ nổi trên cùng) chứ không ở cửa sổ của desktop.
    popup_focus: bool,
    /// Cửa sổ người dùng đã đưa từ lớp nổi vào hẳn một desktop: không tự cho nổi lại.
    pinned_down: HashSet<WinId>,
    /// Cửa sổ app xin toàn màn hình (xdg-shell fullscreen).
    fullscreen: HashSet<WinId>,
    /// Cửa sổ xin phóng to trước khi được xếp (app nhớ lần trước đang phóng to: Android Studio,
    /// Kate…). Xếp vào Desktop 3 thì mở phóng to sẵn; Desktop 1, 2 cửa sổ đã phủ chỗ của nó.
    maximize_on_place: HashSet<WinId>,
    /// Desktop 2 đang phóng to tạm (`Super+F`): chỉ hiện ô đang chọn, chiếm cả vùng; các ô khác ẩn
    /// mà không đổi cỡ. Chuyển sang cửa sổ khác (Alt+Tab, mũi tên, tab trên thanh bar) thì cửa sổ
    /// đó được phóng to.
    zoom: bool,
    pub policy: Policy,
    /// Thứ tự cửa sổ dùng gần nhất, cho Alt+Tab.
    switcher: Switcher,
    windows: HashMap<WinId, W>,
    /// Vị trí đã giao cho từng cửa sổ đang hiện, để đặt lại khi app đổi viền của nó.
    targets: HashMap<WinId, Rectangle32>,
    next: WinId,
}

impl<W> Desks<W> {
    pub fn new() -> Self {
        Self {
            desk: Desk::Two,
            tabs: Tabs::new(),
            tree: TileTree::default(),
            floating: Floating::new(),
            popups: Floating::new(),
            popup_focus: false,
            pinned_down: HashSet::new(),
            fullscreen: HashSet::new(),
            maximize_on_place: HashSet::new(),
            zoom: false,
            policy: Policy::Smart,
            switcher: Switcher::new(),
            windows: HashMap::new(),
            targets: HashMap::new(),
            next: 1,
        }
    }

    pub fn window(&self, id: WinId) -> Option<&W> {
        self.windows.get(&id)
    }

    pub fn windows(&self) -> impl Iterator<Item = (&WinId, &W)> {
        self.windows.iter()
    }

    /// Ghi nhận cửa sổ app vừa tạo. Chưa xếp vào đâu (`place` / `make_popup`): lúc này chưa biết
    /// nó là hộp thoại, cửa sổ cỡ cố định hay xin toàn màn hình; xếp vội thì các ô khác ở Desktop 2
    /// co lại rồi giãn ra.
    pub fn add(&mut self, window: W) -> WinId {
        let id = self.next;
        self.next += 1;
        self.windows.insert(id, window);
        id
    }

    /// Xếp cửa sổ mới vào desktop đang xem và chọn nó (phóng to sẵn ở Desktop 3 nếu app đã xin,
    /// [`Desks::maximize_on_place`]).
    pub fn place(&mut self, id: WinId, usable: Rectangle32) {
        if self.is_placed(id) || !self.windows.contains_key(&id) {
            return;
        }
        if self.maximize_on_place.remove(&id) && self.desk == Desk::Three {
            self.floating.add_new_maximized(id, float_area(usable));
        } else {
            self.insert(id, self.desk, usable, true);
        }
        self.popup_focus = false;
    }

    /// App xin (hay thôi xin) phóng to cửa sổ chưa được xếp: nhớ lại cho lần xếp đầu ([`Desks::place`]).
    pub fn maximize_on_place(&mut self, id: WinId, on: bool) {
        if on && self.windows.contains_key(&id) && !self.is_placed(id) {
            self.maximize_on_place.insert(id);
        } else {
            self.maximize_on_place.remove(&id);
        }
    }

    /// Như [`Desks::place`], ở Desktop 3 thì mở phóng to sẵn (Desktop 1, 2 cửa sổ đã phủ chỗ của nó).
    pub fn place_maximized(&mut self, id: WinId, usable: Rectangle32) {
        if self.desk != Desk::Three || self.is_placed(id) || !self.windows.contains_key(&id) {
            self.place(id, usable);
            return;
        }
        self.floating.add_new_maximized(id, float_area(usable));
        self.popup_focus = false;
    }

    /// Cửa sổ đã được xếp (vào một desktop hoặc lớp nổi).
    pub fn is_placed(&self, id: WinId) -> bool {
        self.desk_of(id).is_some() || self.popups.contains(id)
    }

    /// App xin (`on`) hoặc thôi toàn màn hình. Trả về `true` nếu có đổi.
    pub fn set_fullscreen(&mut self, id: WinId, on: bool) -> bool {
        if on && self.windows.contains_key(&id) { self.fullscreen.insert(id) } else { self.fullscreen.remove(&id) }
    }

    pub fn is_fullscreen(&self, id: WinId) -> bool {
        self.fullscreen.contains(&id)
    }

    /// Cửa sổ toàn màn hình đang hiện (che cả thanh bar, các cửa sổ khác của desktop tạm ẩn): ở lớp
    /// nổi, hoặc của desktop đang xem (Desktop 1: tab đang mở; Desktop 2, 3: ưu tiên cửa sổ đang
    /// chọn).
    pub fn shown_fullscreen(&self) -> Option<WinId> {
        if self.fullscreen.is_empty() {
            return None;
        }
        let fs = |id: &WinId| self.fullscreen.contains(id);
        if let Some(id) = self.popups.focused().filter(fs) {
            return Some(id);
        }
        match self.desk {
            Desk::One => self.tabs.active().filter(fs),
            Desk::Two => self.tree.focused_window().filter(fs).or_else(|| self.tree.windows().into_iter().find(fs)),
            Desk::Three => self
                .floating
                .focused()
                .filter(fs)
                .or_else(|| self.floating.list().into_iter().find(|id| fs(id) && !self.floating.is_minimized(*id))),
        }
    }

    /// Đưa cửa sổ vào một desktop. `new`: cửa sổ vừa mở (ở Desktop 3 thì để app tự chọn cỡ).
    fn insert(&mut self, id: WinId, desk: Desk, usable: Rectangle32, new: bool) {
        match desk {
            Desk::One => self.tabs.add(id),
            Desk::Two => {
                self.tree.insert(id, self.policy, tile_area(usable, self.tree.params.gap as i32));
            }
            Desk::Three if new => self.floating.add_new(id),
            Desk::Three => self.floating.add_moved(id, float_area(usable)),
        }
    }

    /// Bỏ cửa sổ khỏi desktop đang chứa nó; trả về desktop đó.
    fn take(&mut self, id: WinId) -> Option<Desk> {
        if self.tabs.remove(id) {
            Some(Desk::One)
        } else if self.tree.remove(id) {
            // Hết cửa sổ thì thôi phóng to: cửa sổ mở sau được chia ô như thường.
            self.zoom &= !self.tree.is_empty();
            Some(Desk::Two)
        } else if self.floating.remove(id) {
            Some(Desk::Three)
        } else {
            None
        }
    }

    /// Bỏ cửa sổ `id` (app đóng nó). Đang chọn cửa sổ nổi này thì bàn phím về cửa sổ cha `parent`
    /// (đóng hộp thoại thì về app của nó), không có cửa sổ cha thì về cửa sổ của desktop.
    pub fn remove_with_parent(&mut self, id: WinId, parent: Option<WinId>) -> Option<W> {
        let was_focused = self.popup_focus && self.popups.focused() == Some(id);
        let parent = parent.filter(|&p| p != id);
        self.take(id);
        self.floating.forget(id);
        self.popups.remove(id);
        self.popups.forget(id);
        self.pinned_down.remove(&id);
        self.fullscreen.remove(&id);
        self.maximize_on_place.remove(&id);
        self.switcher.forget(id);
        self.targets.remove(&id);
        let window = self.windows.remove(&id);
        if was_focused {
            match parent {
                Some(p) => self.focus(p),
                None => self.popup_focus = false,
            }
        }
        window
    }

    /// Đưa cửa sổ lên lớp nổi (hiện trên mọi desktop) và chọn nó. Trả về `false` nếu nó đã ở đó.
    pub fn make_popup(&mut self, id: WinId) -> bool {
        if self.popups.contains(id) || self.pinned_down.contains(&id) || !self.windows.contains_key(&id) {
            return false;
        }
        self.take(id);
        self.floating.forget(id);
        self.targets.remove(&id);
        self.maximize_on_place.remove(&id);
        self.popups.add_new(id);
        self.popup_focus = true;
        true
    }

    /// App xin thu nhỏ cửa sổ `id`. Cửa sổ tự do (Desktop 3, lớp nổi): ẩn đi, bấm tab trên thanh bar
    /// để hiện lại. Tab đang mở ở Desktop 1: chuyển sang tab dùng gần nhất trong các tab còn lại
    /// (tab vẫn ở trên thanh bar). Trả về `false` nếu không thu nhỏ được: một ô ở Desktop 2, hay tab
    /// duy nhất ở Desktop 1 (cửa sổ vẫn hiện).
    pub fn minimize(&mut self, id: WinId) -> bool {
        if let Some(f) = self.float_of_mut(id) {
            f.minimize(id);
            return true;
        }
        if self.tabs.active() != Some(id) {
            return false;
        }
        let others: Vec<WinId> = self.tabs.list().iter().copied().filter(|&w| w != id).collect();
        let Some(next) = self.switcher.most_recent(&others) else { return false };
        self.tabs.activate(next);
        true
    }

    /// Cửa sổ nằm ở lớp nổi.
    pub fn is_popup(&self, id: WinId) -> bool {
        self.popups.contains(id)
    }

    /// Bộ xếp cửa sổ tự do chứa cửa sổ: lớp nổi, hoặc Desktop 3 (kể cả khi đang xem desktop khác).
    pub fn float_of(&self, id: WinId) -> Option<&Floating> {
        if self.popups.contains(id) {
            Some(&self.popups)
        } else if self.floating.contains(id) {
            Some(&self.floating)
        } else {
            None
        }
    }

    pub fn float_of_mut(&mut self, id: WinId) -> Option<&mut Floating> {
        if self.popups.contains(id) {
            Some(&mut self.popups)
        } else if self.floating.contains(id) {
            Some(&mut self.floating)
        } else {
            None
        }
    }

    /// Desktop đang chứa cửa sổ (`None` với cửa sổ ở lớp nổi).
    pub fn desk_of(&self, id: WinId) -> Option<Desk> {
        if self.tabs.contains(id) {
            Some(Desk::One)
        } else if self.tree.contains(id) {
            Some(Desk::Two)
        } else if self.floating.contains(id) {
            Some(Desk::Three)
        } else {
            None
        }
    }

    /// Cửa sổ tự do đang hiện: ở lớp nổi, hoặc ở Desktop 3 khi đang xem Desktop 3.
    pub fn is_floating(&self, id: WinId) -> bool {
        self.popups.contains(id) || (self.desk == Desk::Three && self.floating.contains(id))
    }

    /// Cửa sổ đang chọn: cửa sổ nổi trên cùng nếu bàn phím đang ở lớp nổi, không thì cửa sổ đang
    /// chọn của desktop đang xem.
    pub fn focused(&self) -> Option<WinId> {
        // Cửa sổ toàn màn hình đang hiện giữ bàn phím (các cửa sổ khác đang bị che).
        if let Some(id) = self.shown_fullscreen() {
            return Some(id);
        }
        if self.popup_focus {
            if let Some(id) = self.popups.focused() {
                return Some(id);
            }
        }
        self.desk_focused()
    }

    fn desk_focused(&self) -> Option<WinId> {
        match self.desk {
            Desk::One => self.tabs.active(),
            Desk::Two => self.tree.focused_window(),
            Desk::Three => self.floating.focused(),
        }
    }

    /// Chọn cửa sổ. Ở Desktop 3 và lớp nổi: đưa lên trên cùng, hiện lại nếu đang thu nhỏ.
    pub fn focus(&mut self, id: WinId) {
        if self.popups.contains(id) {
            self.popups.raise(id);
            self.popup_focus = true;
            return;
        }
        self.popup_focus = false;
        match self.desk_of(id) {
            Some(Desk::One) => {
                self.tabs.activate(id);
            }
            Some(Desk::Two) => {
                self.tree.focus_window(id);
            }
            Some(Desk::Three) => {
                self.floating.raise(id);
            }
            None => {}
        }
    }

    /// Chuyển cửa sổ sang desktop `to` (cửa sổ ở lớp nổi thì thôi nổi, vào hẳn desktop đó). Trả
    /// về `false` nếu nó đã ở đó.
    pub fn move_to(&mut self, id: WinId, to: Desk, usable: Rectangle32) -> bool {
        if self.popups.remove(id) {
            self.popups.forget(id);
            self.pinned_down.insert(id);
            self.insert(id, to, usable, false);
            self.popup_focus = false;
            return true;
        }
        match self.desk_of(id) {
            Some(from) if from != to => {
                self.take(id);
                self.insert(id, to, usable, false);
                true
            }
            _ => false,
        }
    }

    /// Phím mũi tên: Desktop 1 chuyển tab, Desktop 2 chuyển ô, Desktop 3 chọn cửa sổ trước/sau.
    pub fn arrow(&mut self, dir: Direction, usable: Rectangle32) {
        // Đi giữa các cửa sổ của desktop: bàn phím rời lớp nổi.
        self.popup_focus = false;
        match (self.desk, dir) {
            (Desk::One, Direction::Left) => self.tabs.cycle(-1),
            (Desk::One, Direction::Right) => self.tabs.cycle(1),
            (Desk::One, _) => {}
            (Desk::Two, _) => {
                self.tree.focus_dir(dir, tile_area(usable, self.tree.params.gap as i32));
            }
            (Desk::Three, Direction::Left | Direction::Up) => self.floating.cycle(-1),
            (Desk::Three, Direction::Right | Direction::Down) => self.floating.cycle(1),
        }
    }

    /// Cửa sổ đang phóng to tạm ở Desktop 2, khi đang xem Desktop 2.
    pub fn zoomed(&self) -> Option<WinId> {
        if self.zoom && self.desk == Desk::Two { self.tree.focused_window() } else { None }
    }

    /// Bật / tắt phóng to tạm ở Desktop 2 (không có ô nào thì không bật). Trả về `true` nếu có đổi.
    pub fn set_zoom(&mut self, on: bool) -> bool {
        let on = on && !self.tree.is_empty();
        std::mem::replace(&mut self.zoom, on) != on
    }

    /// Cửa sổ `id` là một ô kéo sang chỗ khác được: ở Desktop 2 đang xem, không phóng to tạm, không
    /// có cửa sổ toàn màn hình che.
    pub fn can_drag_tile(&self, id: WinId) -> bool {
        self.desk == Desk::Two && self.tree.contains(id) && !self.zoom && self.shown_fullscreen().is_none()
    }

    /// `Super+Shift+mũi tên` ở Desktop 2: đổi chỗ cửa sổ đang chọn với ô bên cạnh.
    pub fn swap_dir(&mut self, dir: Direction, usable: Rectangle32) -> bool {
        if self.desk != Desk::Two {
            return false;
        }
        self.popup_focus = false;
        self.tree.swap_dir(dir, tile_area(usable, self.tree.params.gap as i32))
    }

    /// `Super+Ctrl+mũi tên` ở Desktop 2: dời khe của ô đang chọn theo mũi tên, mỗi lần
    /// [`RESIZE_STEP`] vùng Desktop 2.
    pub fn resize_dir(&mut self, dir: Direction, usable: Rectangle32) -> bool {
        if self.desk != Desk::Two || self.zoom {
            return false;
        }
        let area = tile_area(usable, self.tree.params.gap as i32);
        let step = match dir {
            Direction::Left | Direction::Right => area.w,
            Direction::Up | Direction::Down => area.h,
        } * RESIZE_STEP;
        self.tree.resize_dir(dir, step, area)
    }

    /// Chỗ thả khi đang kéo cửa sổ `id` của Desktop 2 tới điểm `pos` (xem `TileTree::drop_target`).
    pub fn drop_target(&self, id: WinId, pos: (f64, f64), usable: Rectangle32) -> Option<DropTarget> {
        if !self.can_drag_tile(id) {
            return None;
        }
        self.tree.drop_target(id, pos.0 as f32, pos.1 as f32, tile_area(usable, self.tree.params.gap as i32))
    }

    /// Thả cửa sổ `id` đang kéo vào chỗ `drop`; cửa sổ được chọn.
    pub fn apply_drop(&mut self, id: WinId, drop: DropTarget) -> bool {
        if !self.can_drag_tile(id) {
            return false;
        }
        self.popup_focus = false;
        self.tree.apply_drop(id, drop)
    }

    /// Alt+Tab (`step = 1`) / Alt+Shift+Tab (`-1`): chọn cửa sổ dùng gần nhất trên desktop đang
    /// xem (kể cả cửa sổ ở lớp nổi). Giữ Alt bấm tiếp thì lùi về cửa sổ dùng lâu hơn (xem
    /// `layout::Switcher`).
    pub fn switch(&mut self, step: isize) {
        let mut wins = match self.desk {
            Desk::One => self.tabs.list().to_vec(),
            Desk::Two => self.tree.windows(),
            Desk::Three => self.floating.list(),
        };
        wins.extend(self.popups.list());
        if let Some(id) = self.switcher.step(&wins, self.focused(), step) {
            self.focus(id);
        }
    }

    /// Đang giữ Alt sau khi bấm Alt+Tab.
    pub fn switching(&self) -> bool {
        self.switcher.is_running()
    }

    /// Thả Alt sau Alt+Tab: cửa sổ đang chọn thành cửa sổ dùng gần nhất.
    pub fn finish_switch(&mut self) {
        let focused = self.focused();
        self.switcher.finish(focused);
    }

    /// Ghi lại cửa sổ đang chọn là cửa sổ dùng gần nhất (gọi mỗi lần xếp lại cửa sổ).
    pub fn note_focus(&mut self) {
        if let Some(id) = self.focused() {
            self.switcher.focused(id);
        }
    }

    /// Các cửa sổ đang hiện và vị trí của chúng trên màn hình, dưới cùng trước: cửa sổ của desktop
    /// đang xem, rồi tới lớp nổi. Có cửa sổ toàn màn hình thì chỉ nó, phủ cả màn hình `full`.
    pub fn visible(&mut self, usable: Rectangle32, full: Rectangle32) -> Vec<(WinId, Rectangle32)> {
        if let Some(id) = self.shown_fullscreen() {
            self.targets = [(id, full)].into_iter().collect();
            return vec![(id, full)];
        }
        let mut list = match self.desk {
            Desk::One => self.tabs.active().map(|id| vec![(id, usable)]).unwrap_or_default(),
            // Phóng to tạm: như Desktop 1, cửa sổ đang chọn chiếm cả vùng, không chừa lề.
            Desk::Two if self.zoom => self.tree.focused_window().map(|id| vec![(id, usable)]).unwrap_or_default(),
            Desk::Two => {
                let lay = self.tree.layout(tile_area(usable, self.tree.params.gap as i32));
                let leaves = self.tree.leaves();
                lay.tiles
                    .iter()
                    .filter_map(|t| {
                        let leaf = leaves.iter().find(|l| l.id == t.leaf)?;
                        Some((leaf.active, to_rect(t.rect)))
                    })
                    .collect()
            }
            Desk::Three => {
                self.floating.visible(float_area(usable)).into_iter().map(|p| (p.id, from_geo(p.geo))).collect()
            }
        };
        list.extend(self.popups.visible(float_area(usable)).into_iter().map(|p| (p.id, from_geo(p.geo))));
        self.targets = list.iter().copied().collect();
        list
    }

    pub fn target(&self, id: WinId) -> Option<Rectangle32> {
        self.targets.get(&id).copied()
    }
}

impl<W: PartialEq> Desks<W> {
    pub fn id_of_window(&self, window: &W) -> Option<WinId> {
        self.windows.iter().find(|(_, w)| *w == window).map(|(id, _)| *id)
    }
}

/// Phần cần cửa sổ thật của Smithay: tìm theo bề mặt Wayland, cửa sổ cha.
impl Desks<Window> {
    pub fn id_of(&self, surface: &WlSurface) -> Option<WinId> {
        self.windows
            .iter()
            .find(|(_, w)| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
            .map(|(id, _)| *id)
    }

    /// Bỏ cửa sổ `id` (xem `remove_with_parent`; cửa sổ cha lấy theo xdg-shell).
    pub fn remove(&mut self, id: WinId) -> Option<Window> {
        let parent = self.windows.get(&id).and_then(|w| w.toplevel()?.parent()).and_then(|p| self.id_of(&p));
        self.remove_with_parent(id, parent)
    }
}

/// Vùng chia ô của Desktop 2: vùng còn trống trừ lề `out` mỗi bên.
pub fn tile_area(usable: Rectangle32, out: i32) -> Rect {
    Rect::new(
        (usable.loc.x + out) as f32,
        (usable.loc.y + out) as f32,
        (usable.size.w - 2 * out).max(1) as f32,
        (usable.size.h - 2 * out).max(1) as f32,
    )
}

/// Vùng cho cửa sổ tự do ở Desktop 3: cả vùng còn trống, không chừa lề.
pub fn float_area(usable: Rectangle32) -> Geo {
    Geo::new(usable.loc.x, usable.loc.y, usable.size.w.max(1), usable.size.h.max(1))
}

fn from_geo(g: Geo) -> Rectangle32 {
    Rectangle::new((g.x, g.y).into(), (g.w.max(1), g.h.max(1)).into())
}

/// Đổi vùng của `layout` (số thực) ra pixel nguyên, làm tròn từng mép.
pub fn to_rect(r: Rect) -> Rectangle32 {
    let (x, y) = (r.x.round() as i32, r.y.round() as i32);
    let (x2, y2) = ((r.x + r.w).round() as i32, (r.y + r.h).round() as i32);
    Rectangle::new((x, y).into(), ((x2 - x).max(1), (y2 - y).max(1)).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle32 {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    /// Màn hình 1000×700, thanh bar giữ 34 px trên cùng.
    const FULL: (i32, i32, i32, i32) = (0, 0, 1000, 700);
    const USABLE: (i32, i32, i32, i32) = (0, 34, 1000, 666);

    fn open(d: &mut Desks<&'static str>, name: &'static str) -> WinId {
        let id = d.add(name);
        let (x, y, w, h) = USABLE;
        d.place(id, rect(x, y, w, h));
        id
    }

    fn visible(d: &mut Desks<&'static str>) -> Vec<(WinId, Rectangle32)> {
        let ((x, y, w, h), (fx, fy, fw, fh)) = (USABLE, FULL);
        d.visible(rect(x, y, w, h), rect(fx, fy, fw, fh))
    }

    #[test]
    fn desk_numbers() {
        assert_eq!(Desk::from_number(3).map(Desk::number), Some(3));
        assert_eq!(Desk::from_number(4), None);
        assert_eq!(Desk::Three.next(), Desk::One);
    }

    #[test]
    fn desktop_two_splits_and_desktop_one_shows_one_window() {
        let mut d = Desks::new();
        assert_eq!(d.desk, Desk::Two, "mở máy ở Desktop 2");
        let a = open(&mut d, "a");
        let b = open(&mut d, "b");
        assert_eq!(d.focused(), Some(b), "cửa sổ mới được chọn");
        let shown = visible(&mut d);
        assert_eq!(shown.len(), 2, "Desktop 2 chia ô");
        assert!(shown.iter().all(|(_, r)| r.loc.y >= 34), "không đè lên thanh bar");
        assert_eq!(d.target(a), shown.iter().find(|(id, _)| *id == a).map(|(_, r)| *r));

        d.desk = Desk::One;
        let c = open(&mut d, "c");
        let e = open(&mut d, "e");
        let (x, y, w, h) = USABLE;
        assert_eq!(visible(&mut d), [(e, rect(x, y, w, h))], "Desktop 1: chỉ tab đang mở, phủ vùng trống");
        d.focus(c);
        assert_eq!(visible(&mut d), [(c, rect(x, y, w, h))]);
        assert_eq!(d.desk_of(c), Some(Desk::One));
        assert_eq!(d.desk_of(a), Some(Desk::Two));
    }

    #[test]
    fn windows_move_between_desktops() {
        let mut d = Desks::new();
        let a = open(&mut d, "a");
        let (x, y, w, h) = USABLE;
        assert!(d.move_to(a, Desk::Three, rect(x, y, w, h)));
        assert_eq!(d.desk_of(a), Some(Desk::Three));
        assert!(!d.move_to(a, Desk::Three, rect(x, y, w, h)), "đã ở đó");
        assert!(visible(&mut d).is_empty(), "Desktop 2 giờ trống");
        assert!(!d.is_floating(a), "chỉ tính là tự do khi đang xem Desktop 3");
        d.desk = Desk::Three;
        assert!(d.is_floating(a));
        let shown = visible(&mut d);
        assert_eq!(shown.len(), 1, "chuyển sang thì có sẵn một cỡ vừa phải");
        assert!(rect(x, y, w, h).contains_rect(shown[0].1));
    }

    #[test]
    fn maximize_asked_before_placing_opens_maximized_on_desktop_three_only() {
        let mut d = Desks::new();
        let (x, y, w, h) = USABLE;
        d.desk = Desk::Three;
        let studio = d.add("Android Studio");
        d.maximize_on_place(studio, true);
        d.place(studio, rect(x, y, w, h));
        assert!(d.floating.is_maximized(studio), "app nhớ lần trước đang phóng to");
        d.float_of_mut(studio).unwrap().set_maximized(studio, false, float_area(rect(x, y, w, h)));
        let shown = visible(&mut d);
        assert!(shown[0].1.size.w < w, "bỏ phóng to thì về một cỡ vừa phải");

        let kate = d.add("Kate");
        d.maximize_on_place(kate, true);
        d.maximize_on_place(kate, false);
        d.place(kate, rect(x, y, w, h));
        assert!(!d.floating.is_maximized(kate), "app thôi xin trước khi hiện");

        d.desk = Desk::Two;
        let tile = d.add("ô");
        d.maximize_on_place(tile, true);
        d.place(tile, rect(x, y, w, h));
        assert_eq!(d.desk_of(tile), Some(Desk::Two));
        d.maximize_on_place(tile, true);
        assert!(d.maximize_on_place.is_empty(), "chỉ nhớ cho cửa sổ chưa xếp");
    }

    #[test]
    fn popups_float_over_every_desktop_and_return_focus_to_their_parent() {
        let mut d = Desks::new();
        let app = open(&mut d, "app");
        let dialog = d.add("hộp thoại");
        assert!(d.make_popup(dialog));
        assert!(!d.make_popup(dialog), "đã nổi");
        assert!(d.is_popup(dialog) && d.desk_of(dialog).is_none());
        assert_eq!(d.focused(), Some(dialog));
        assert!(visible(&mut d).iter().all(|(id, _)| *id != dialog), "chưa biết cỡ thì chưa hiện");
        // App vẽ khung đầu tiên: biết cỡ, hiện ra.
        let (x, y, w, h) = USABLE;
        d.float_of_mut(dialog).unwrap().committed(dialog, 400, 300, float_area(rect(x, y, w, h)));
        for desk in [Desk::One, Desk::Two, Desk::Three] {
            d.desk = desk;
            assert!(visible(&mut d).iter().any(|(id, _)| *id == dialog), "nổi trên {desk:?}");
        }
        d.desk = Desk::Two;
        assert_eq!(d.remove_with_parent(dialog, Some(app)), Some("hộp thoại"));
        assert_eq!(d.focused(), Some(app), "đóng hộp thoại thì về app của nó");
        assert!(d.window(dialog).is_none());
        // Kéo một cửa sổ nổi vào hẳn desktop thì nó không tự nổi lại.
        let tool = d.add("tool");
        d.make_popup(tool);
        assert!(d.move_to(tool, Desk::Two, rect(x, y, w, h)));
        assert!(!d.make_popup(tool));
    }

    #[test]
    fn minimize_hides_tabs_and_free_windows_but_not_tiles() {
        let mut d = Desks::new();
        let tile = open(&mut d, "ô");
        assert!(!d.minimize(tile), "Desktop 2 không thu nhỏ: cửa sổ vẫn hiện");
        d.desk = Desk::One;
        let a = open(&mut d, "a");
        assert!(!d.minimize(a), "tab duy nhất: không có gì để hiện thay");
        let b = open(&mut d, "b");
        let c = open(&mut d, "c");
        d.focus(a);
        d.note_focus();
        d.focus(c);
        d.note_focus();
        assert!(d.minimize(c));
        assert_eq!(d.focused(), Some(a), "về tab dùng gần nhất, không phải tab kế bên");
        assert_eq!(d.desk_of(c), Some(Desk::One), "tab vẫn còn trên thanh bar");
        assert!(!d.minimize(b), "tab đang ẩn thì thôi");
        d.focus(c);
        assert_eq!(visible(&mut d)[0].0, c, "bấm tab thì hiện lại");
    }

    #[test]
    fn fullscreen_covers_the_bar_and_takes_the_keyboard() {
        let mut d = Desks::new();
        let a = open(&mut d, "a");
        let b = open(&mut d, "b");
        assert!(d.set_fullscreen(a, true));
        assert_eq!(d.shown_fullscreen(), Some(a));
        assert_eq!(d.focused(), Some(a));
        let (fx, fy, fw, fh) = FULL;
        assert_eq!(visible(&mut d), [(a, rect(fx, fy, fw, fh))], "chỉ nó, che cả thanh bar");
        d.desk = Desk::One;
        assert_eq!(d.shown_fullscreen(), None, "desktop khác không bị che");
        d.desk = Desk::Two;
        assert!(d.set_fullscreen(a, false));
        assert_eq!(d.shown_fullscreen(), None);
        assert_eq!(d.remove_with_parent(b, None), Some("b"));
        assert!(!d.set_fullscreen(b, true), "cửa sổ không còn thì thôi");
    }
    #[test]
    fn zoom_shows_the_focused_tile_over_the_whole_area() {
        let mut d = Desks::new();
        let a = open(&mut d, "a");
        let b = open(&mut d, "b");
        let tiles = visible(&mut d);
        assert!(d.set_zoom(true));
        assert!(!d.set_zoom(true), "đã bật");
        let (x, y, w, h) = USABLE;
        assert_eq!(visible(&mut d), [(b, rect(x, y, w, h))], "chỉ ô đang chọn, phủ cả vùng trống");
        assert_eq!(d.zoomed(), Some(b));
        // Chọn cửa sổ khác (Alt+Tab, tab trên thanh bar): cửa sổ đó được phóng to.
        d.focus(a);
        assert_eq!(visible(&mut d), [(a, rect(x, y, w, h))]);
        // Sang desktop khác rồi về: vẫn phóng to.
        d.desk = Desk::One;
        assert_eq!(d.zoomed(), None);
        d.desk = Desk::Two;
        assert_eq!(d.zoomed(), Some(a));
        assert!(!d.can_drag_tile(a), "đang phóng to thì không kéo đổi ô");
        assert!(d.set_zoom(false));
        assert_eq!(visible(&mut d), tiles, "về đúng các ô cũ");
        // Đóng hết cửa sổ: thôi phóng to, cửa sổ mới chia ô như thường.
        d.set_zoom(true);
        d.remove_with_parent(a, None);
        d.remove_with_parent(b, None);
        assert!(!d.set_zoom(false), "đã tự tắt");
        let c = open(&mut d, "c");
        assert_eq!(d.zoomed(), None);
        assert!(!d.set_zoom(false));
        assert_eq!(d.focused(), Some(c));
    }

    #[test]
    fn tiles_swap_resize_and_drop_only_on_desktop_two() {
        let mut d = Desks::new();
        let a = open(&mut d, "a");
        let b = open(&mut d, "b");
        let (x, y, w, h) = USABLE;
        let usable = rect(x, y, w, h);
        let before = visible(&mut d);
        let at = |list: &[(WinId, Rectangle32)], id| list.iter().find(|(i, _)| *i == id).map(|(_, r)| *r).unwrap();
        // b (bên phải) đổi chỗ với a.
        assert!(d.swap_dir(Direction::Left, usable));
        let after = visible(&mut d);
        assert_eq!(at(&after, b), at(&before, a));
        assert_eq!(d.focused(), Some(b));
        // Đổi cỡ: khe sang phải, b (giờ bên trái) rộng ra.
        assert!(d.resize_dir(Direction::Right, usable));
        assert!(at(&visible(&mut d), b).size.w > at(&after, b).size.w);
        // Kéo a thả vào giữa ô của b: đổi chỗ lại.
        let rb = at(&visible(&mut d), b);
        let center = ((rb.loc.x + rb.size.w / 2) as f64, (rb.loc.y + rb.size.h / 2) as f64);
        let drop = d.drop_target(a, center, usable).expect("thả được");
        assert!(d.apply_drop(a, drop));
        assert_eq!(d.focused(), Some(a));
        assert_eq!(at(&visible(&mut d), a).loc, rb.loc);
        // Desktop khác: không làm gì.
        d.desk = Desk::One;
        assert!(!d.swap_dir(Direction::Left, usable));
        assert!(!d.resize_dir(Direction::Left, usable));
        assert_eq!(d.drop_target(a, center, usable), None);
    }
}
