#![cfg(target_os = "linux")]
//! Hai desktop: Desktop 1 dùng `layout::Tabs` (mỗi cửa sổ toàn màn hình, chỉ hiện một),
//! Desktop 2 dùng `layout::TileTree` (tự chia ô). File này chỉ giữ mô hình; việc đặt cửa sổ
//! lên màn hình và báo kích thước cho app nằm ở `Comp::arrange`.
//!
//! Mọi hàm nhận `usable`: vùng màn hình còn lại sau khi trừ chỗ thanh bar (và các bề mặt
//! layer-shell khác) giữ riêng.

use std::collections::HashMap;

use layout::{Direction, Policy, Rect, Tabs, TileTree, WinId};
use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};

/// Lề quanh vùng chia ô của Desktop 2.
pub const OUT: i32 = 8;

pub type Rectangle32 = Rectangle<i32, Logical>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desk {
    One,
    Two,
}

impl Desk {
    pub fn number(self) -> u8 {
        match self {
            Desk::One => 1,
            Desk::Two => 2,
        }
    }
}

pub struct Desks {
    pub desk: Desk,
    pub tabs: Tabs,
    pub tree: TileTree,
    pub policy: Policy,
    windows: HashMap<WinId, Window>,
    /// Vị trí đã giao cho từng cửa sổ đang hiện, để đặt lại khi app đổi viền của nó.
    targets: HashMap<WinId, Rectangle32>,
    next: WinId,
}

impl Desks {
    pub fn new() -> Self {
        Self {
            desk: Desk::Two,
            tabs: Tabs::new(),
            tree: TileTree::default(),
            policy: Policy::Smart,
            windows: HashMap::new(),
            targets: HashMap::new(),
            next: 1,
        }
    }

    pub fn window(&self, id: WinId) -> Option<&Window> {
        self.windows.get(&id)
    }

    pub fn windows(&self) -> impl Iterator<Item = (&WinId, &Window)> {
        self.windows.iter()
    }

    pub fn id_of(&self, surface: &WlSurface) -> Option<WinId> {
        self.windows
            .iter()
            .find(|(_, w)| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
            .map(|(id, _)| *id)
    }

    pub fn id_of_window(&self, window: &Window) -> Option<WinId> {
        self.windows.iter().find(|(_, w)| *w == window).map(|(id, _)| *id)
    }

    /// Thêm cửa sổ mới vào desktop đang xem.
    pub fn add(&mut self, window: Window, usable: Rectangle32) -> WinId {
        let id = self.next;
        self.next += 1;
        self.windows.insert(id, window);
        match self.desk {
            Desk::One => self.tabs.add(id),
            Desk::Two => {
                self.tree.insert(id, self.policy, tile_area(usable));
            }
        }
        id
    }

    pub fn remove(&mut self, id: WinId) -> Option<Window> {
        if !self.tabs.remove(id) {
            self.tree.remove(id);
        }
        self.targets.remove(&id);
        self.windows.remove(&id)
    }

    pub fn focused(&self) -> Option<WinId> {
        match self.desk {
            Desk::One => self.tabs.active(),
            Desk::Two => self.tree.focused_window(),
        }
    }

    pub fn focus(&mut self, id: WinId) {
        if !self.tabs.activate(id) {
            self.tree.focus_window(id);
        }
    }

    /// Chuyển cửa sổ sang desktop kia.
    pub fn move_to_other(&mut self, id: WinId, usable: Rectangle32) {
        if self.tabs.remove(id) {
            self.tree.insert(id, self.policy, tile_area(usable));
        } else if self.tree.remove(id) {
            self.tabs.add(id);
        }
    }

    /// Phím mũi tên: Desktop 1 chuyển tab, Desktop 2 chuyển ô.
    pub fn arrow(&mut self, dir: Direction, usable: Rectangle32) {
        match (self.desk, dir) {
            (Desk::One, Direction::Left) => self.tabs.cycle(-1),
            (Desk::One, Direction::Right) => self.tabs.cycle(1),
            (Desk::One, _) => {}
            (Desk::Two, _) => {
                self.tree.focus_dir(dir, tile_area(usable));
            }
        }
    }

    /// Các cửa sổ đang hiện và vị trí của chúng trên màn hình.
    pub fn visible(&mut self, usable: Rectangle32) -> Vec<(WinId, Rectangle32)> {
        let list = match self.desk {
            Desk::One => self.tabs.active().map(|id| vec![(id, usable)]).unwrap_or_default(),
            Desk::Two => {
                let lay = self.tree.layout(tile_area(usable));
                let leaves = self.tree.leaves();
                lay.tiles
                    .iter()
                    .filter_map(|t| {
                        let leaf = leaves.iter().find(|l| l.id == t.leaf)?;
                        Some((leaf.active, to_rect(t.rect)))
                    })
                    .collect()
            }
        };
        self.targets = list.iter().copied().collect();
        list
    }

    pub fn target(&self, id: WinId) -> Option<Rectangle32> {
        self.targets.get(&id).copied()
    }
}

/// Vùng chia ô của Desktop 2: vùng còn trống trừ lề.
pub fn tile_area(usable: Rectangle32) -> Rect {
    Rect::new(
        (usable.loc.x + OUT) as f32,
        (usable.loc.y + OUT) as f32,
        (usable.size.w - 2 * OUT).max(1) as f32,
        (usable.size.h - 2 * OUT).max(1) as f32,
    )
}

fn to_rect(r: Rect) -> Rectangle32 {
    let (x, y) = (r.x.round() as i32, r.y.round() as i32);
    let (x2, y2) = ((r.x + r.w).round() as i32, (r.y + r.h).round() as i32);
    Rectangle::new((x, y).into(), ((x2 - x).max(1), (y2 - y).max(1)).into())
}
