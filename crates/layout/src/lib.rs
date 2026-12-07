//! Bố cục cửa sổ cho ba desktop.
//!
//! - [`Tabs`]: Desktop 1. Mọi cửa sổ toàn màn hình, mỗi lúc chỉ hiện một cửa sổ, chuyển qua lại như tab.
//! - [`TileTree`]: Desktop 2. Một vùng cố định tự chia ô cho cửa sổ mới, kéo khe giữa hai ô để đổi tỉ lệ.
//! - [`Floating`]: Desktop 3. Cửa sổ tự do, kéo thả chồng lên nhau như KDE.
//! - [`Switcher`]: Alt+Tab, chuyển sang cửa sổ dùng gần nhất trên desktop đang xem.
//!
//! Crate này không phụ thuộc thư viện giao diện hay compositor nào: compositor dùng nó để xếp
//! cửa sổ thật, và mọi luật xếp đều có test chạy được trên mọi hệ điều hành.

use std::collections::HashMap;

mod floating;
mod switcher;
pub use floating::{Anchor, Floating, Geo, Placed, Snap, SplitDrop};
pub use switcher::Switcher;

pub type WinId = u64;
pub type NodeId = u64;

/// Hình chữ nhật, đơn vị pixel logic.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn area(&self) -> f32 {
        self.w * self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// Hướng chia của một nhóm ô.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Các ô đặt cạnh nhau, từ trái sang phải.
    Row,
    /// Các ô xếp chồng, từ trên xuống dưới.
    Col,
}

/// Hướng chuyển ô đang chọn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Cách Desktop 2 đặt cửa sổ mới.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Policy {
    /// Chia đôi ô đang chọn theo cạnh dài hơn. Ô đang chọn quá nhỏ thì chia ô lớn nhất.
    /// Không còn ô nào đủ lớn thì cửa sổ mới thành tab trong ô đang chọn.
    #[default]
    Smart,
    /// Cửa sổ đầu tiên chiếm cột trái, các cửa sổ sau xếp chồng ở cột phải.
    MasterStack,
}

/// Các ngưỡng kích thước, đơn vị pixel logic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Khe giữa hai ô.
    pub gap: f32,
    /// Ô mới phải rộng ít nhất chừng này mới được tạo.
    pub min_w: f32,
    /// Ô mới phải cao ít nhất chừng này mới được tạo.
    pub min_h: f32,
    /// Khi kéo khe, mỗi ô giữ tối thiểu chừng này.
    pub min_drag: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self { gap: 8.0, min_w: 300.0, min_h: 200.0, min_drag: 120.0 }
    }
}

/// Ô lá: chứa một hoặc nhiều cửa sổ. Nhiều cửa sổ thì hiện dạng tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    pub id: NodeId,
    pub wins: Vec<WinId>,
    pub active: WinId,
    pub weight: f32,
}

/// Nhóm ô chia theo một hướng. `weight` của mỗi con quyết định tỉ lệ của nó.
#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub id: NodeId,
    pub dir: Dir,
    pub children: Vec<Node>,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(Leaf),
    Split(Split),
}

impl Node {
    pub fn id(&self) -> NodeId {
        match self {
            Node::Leaf(l) => l.id,
            Node::Split(s) => s.id,
        }
    }

    pub fn weight(&self) -> f32 {
        match self {
            Node::Leaf(l) => l.weight,
            Node::Split(s) => s.weight,
        }
    }

    fn set_weight(&mut self, w: f32) {
        match self {
            Node::Leaf(l) => l.weight = w,
            Node::Split(s) => s.weight = w,
        }
    }

    fn first_leaf(&self) -> &Leaf {
        match self {
            Node::Leaf(l) => l,
            Node::Split(s) => s.children[0].first_leaf(),
        }
    }

    fn collect_leaves<'a>(&'a self, out: &mut Vec<&'a Leaf>) {
        match self {
            Node::Leaf(l) => out.push(l),
            Node::Split(s) => s.children.iter().for_each(|c| c.collect_leaves(out)),
        }
    }
}

/// Kết quả của một lần thêm cửa sổ vào Desktop 2, để giao diện báo cho người dùng biết.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// Desktop đang trống, cửa sổ chiếm cả vùng.
    First,
    /// Chia ô đang hiện cửa sổ `beside`. `fallback` nghĩa là ô đang chọn quá nhỏ
    /// nên phải chia ô lớn nhất.
    Split { beside: WinId, dir: Dir, fallback: bool },
    /// Không còn ô nào đủ lớn, cửa sổ thành tab cạnh `with`.
    Tab { with: WinId },
}

/// Một ô sau khi tính bố cục.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub leaf: NodeId,
    pub rect: Rect,
}

/// Khe kéo được giữa hai ô con `index` và `index + 1` của một nhóm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub split: NodeId,
    pub index: usize,
    pub dir: Dir,
    pub rect: Rect,
    /// Phần của ô đứng trước trong cặp, từ 0 đến 1.
    pub ratio: f32,
}

/// Bố cục tính được cho một vùng màn hình.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub tiles: Vec<Tile>,
    pub dividers: Vec<Divider>,
    rects: HashMap<NodeId, Rect>,
}

impl Layout {
    /// Vị trí của một node bất kỳ (ô lá hoặc nhóm).
    pub fn rect(&self, id: NodeId) -> Option<Rect> {
        self.rects.get(&id).copied()
    }
}

/// Chỗ thả khi kéo một cửa sổ ở Desktop 2 (xem [`TileTree::drop_target`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropTarget {
    /// Ô dưới con trỏ.
    pub leaf: NodeId,
    /// `None`: đổi chỗ với ô đó. `Some(hướng)`: chia ô đó, cửa sổ vào nửa phía `hướng`.
    pub side: Option<Direction>,
    /// Vùng cửa sổ sẽ chiếm sau khi thả, để vẽ khung xem trước.
    pub rect: Rect,
}

/// Thả trong phần này (tính theo cỡ ô) sát một mép là chia ô ở mép đó; vào sâu hơn là đổi chỗ.
const DROP_EDGE: f32 = 0.25;

// ---------------------------------------------------------------------------
// Desktop 1
// ---------------------------------------------------------------------------

/// Desktop 1: danh sách cửa sổ toàn màn hình, một cửa sổ đang mở.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tabs {
    list: Vec<WinId>,
    active: Option<WinId>,
}

impl Tabs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn list(&self) -> &[WinId] {
        &self.list
    }

    pub fn active(&self) -> Option<WinId> {
        self.active
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn contains(&self, win: WinId) -> bool {
        self.list.contains(&win)
    }

    fn active_index(&self) -> Option<usize> {
        let a = self.active?;
        self.list.iter().position(|&w| w == a)
    }

    /// Thêm cửa sổ ngay sau tab đang mở và chuyển sang nó, giống mở tab mới trong trình duyệt.
    pub fn add(&mut self, win: WinId) {
        let at = self.active_index().map_or(self.list.len(), |i| i + 1);
        self.list.insert(at, win);
        self.active = Some(win);
    }

    /// Đóng một tab. Nếu đó là tab đang mở thì chuyển sang tab bên phải, hết thì bên trái.
    pub fn remove(&mut self, win: WinId) -> bool {
        let Some(i) = self.list.iter().position(|&w| w == win) else {
            return false;
        };
        self.list.remove(i);
        if self.active == Some(win) {
            self.active = self.list.get(i.min(self.list.len().saturating_sub(1))).copied();
        }
        true
    }

    pub fn activate(&mut self, win: WinId) -> bool {
        if self.contains(win) {
            self.active = Some(win);
            true
        } else {
            false
        }
    }

    /// Chuyển tab theo vòng: `step = 1` là tab sau, `-1` là tab trước.
    pub fn cycle(&mut self, step: isize) {
        let n = self.list.len() as isize;
        if n == 0 {
            return;
        }
        let i = self.active_index().unwrap_or(0) as isize;
        self.active = Some(self.list[(i + step).rem_euclid(n) as usize]);
    }
}

// ---------------------------------------------------------------------------
// Desktop 2
// ---------------------------------------------------------------------------

/// Desktop 2: cây chia ô. Lá là ô chứa cửa sổ, nhánh là nhóm ô chia theo một hướng.
#[derive(Clone, Debug)]
pub struct TileTree {
    root: Option<Node>,
    focus: Option<NodeId>,
    /// Các ô vừa được chọn, gần đây nhất ở cuối (tối đa [`RECENT`]): mũi tên có nhiều ô sát cạnh
    /// như nhau thì về ô vừa ở (bấm Lên rồi Xuống là về đúng chỗ cũ).
    recent: Vec<NodeId>,
    next_id: NodeId,
    pub params: Params,
}

/// Số ô nhớ trong [`TileTree::recent`].
const RECENT: usize = 32;

impl Default for TileTree {
    fn default() -> Self {
        Self::new(Params::default())
    }
}

enum MasterShape {
    Empty,
    Single { leaf: NodeId, win: WinId },
    StackLeaf(NodeId),
    StackCol(NodeId),
    Other,
}

impl TileTree {
    pub fn new(params: Params) -> Self {
        Self { root: None, focus: None, recent: Vec::new(), next_id: 1, params }
    }

    pub fn root(&self) -> Option<&Node> {
        self.root.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Các ô lá theo thứ tự trái sang phải, trên xuống dưới.
    pub fn leaves(&self) -> Vec<&Leaf> {
        let mut out = Vec::new();
        if let Some(r) = &self.root {
            r.collect_leaves(&mut out);
        }
        out
    }

    /// Mọi cửa sổ, theo thứ tự ô rồi thứ tự tab.
    pub fn windows(&self) -> Vec<WinId> {
        self.leaves().iter().flat_map(|l| l.wins.iter().copied()).collect()
    }

    pub fn len(&self) -> usize {
        self.leaves().iter().map(|l| l.wins.len()).sum()
    }

    pub fn contains(&self, win: WinId) -> bool {
        self.leaf_of(win).is_some()
    }

    /// Ô đang chọn. Nếu ô đó vừa bị xoá thì trả về ô đầu tiên.
    pub fn focused(&self) -> Option<&Leaf> {
        let leaves = self.leaves();
        leaves.iter().find(|l| Some(l.id) == self.focus).or(leaves.first()).copied()
    }

    pub fn focused_window(&self) -> Option<WinId> {
        self.focused().map(|l| l.active)
    }

    pub fn focus_leaf(&mut self, id: NodeId) -> bool {
        if self.find_leaf(id).is_some() {
            self.set_focus(id);
            true
        } else {
            false
        }
    }

    /// Chọn một cửa sổ: đưa tab của nó lên trước và chọn ô chứa nó.
    pub fn focus_window(&mut self, win: WinId) -> bool {
        let Some(lid) = self.leaf_of(win) else {
            return false;
        };
        if let Some(l) = self.find_leaf_mut(lid) {
            l.active = win;
        }
        self.set_focus(lid);
        true
    }

    /// Tính vị trí mọi ô và mọi khe trong vùng `area`.
    pub fn layout(&self, area: Rect) -> Layout {
        let mut out = Layout::default();
        if let Some(root) = &self.root {
            walk(root, area, self.params.gap, &mut out);
        }
        out
    }

    /// Thêm một cửa sổ theo `policy`. `area` là vùng màn hình hiện tại của Desktop 2.
    pub fn insert(&mut self, win: WinId, policy: Policy, area: Rect) -> Placement {
        match policy {
            Policy::Smart => self.insert_smart(win, area),
            Policy::MasterStack => self.insert_master(win, area),
        }
    }

    /// Bỏ một cửa sổ. Ô trống đi thì ô bên cạnh nở ra lấp chỗ, tỉ lệ các ô khác giữ nguyên.
    pub fn remove(&mut self, win: WinId) -> bool {
        let Some(lid) = self.leaf_of(win) else {
            return false;
        };
        let emptied = {
            let leaf = self.find_leaf_mut(lid).expect("ô vừa tìm thấy");
            let idx = leaf.wins.iter().position(|&w| w == win).expect("cửa sổ nằm trong ô");
            leaf.wins.remove(idx);
            if leaf.active == win && !leaf.wins.is_empty() {
                leaf.active = leaf.wins[idx.saturating_sub(1)];
            }
            leaf.wins.is_empty()
        };
        if !emptied {
            return true;
        }
        let Some((pid, idx)) = self.parent_of(lid) else {
            self.root = None;
            self.focus = None;
            self.recent.clear();
            return true;
        };
        let (neighbor, collapse) = {
            let p = self.find_split_mut(pid).expect("nhóm cha");
            let removed = p.children.remove(idx);
            let n = &mut p.children[idx.saturating_sub(1)];
            n.set_weight(n.weight() + removed.weight());
            (n.first_leaf().id, p.children.len() == 1)
        };
        if collapse {
            self.collapse(pid);
        }
        self.recent.retain(|&r| r != lid);
        if self.focus == Some(lid) {
            self.set_focus(neighbor);
        }
        true
    }

    /// Kéo khe giữa ô `index` và `index + 1` của nhóm `split` tới vị trí `pos`
    /// (toạ độ x với nhóm `Row`, y với nhóm `Col`). Mỗi ô giữ tối thiểu `min_drag`.
    pub fn drag_divider(&mut self, split: NodeId, index: usize, pos: f32, area: Rect) {
        let lay = self.layout(area);
        let Params { gap, min_drag, .. } = self.params;
        let Some(s) = self.find_split(split) else { return };
        if index + 1 >= s.children.len() {
            return;
        }
        let dir = s.dir;
        let (Some(ra), Some(rb)) = (lay.rect(s.children[index].id()), lay.rect(s.children[index + 1].id())) else {
            return;
        };
        let (start, pair) = match dir {
            Dir::Row => (ra.x, ra.w + rb.w),
            Dir::Col => (ra.y, ra.h + rb.h),
        };
        if pair <= 0.0 {
            return;
        }
        let lo = min_drag.min(pair / 2.0);
        let hi = (pair - min_drag).max(pair / 2.0);
        let len_a = (pos - start - gap / 2.0).clamp(lo, hi);
        let s = self.find_split_mut(split).expect("nhóm vừa tìm thấy");
        let sum = s.children[index].weight() + s.children[index + 1].weight();
        let wa = sum * len_a / pair;
        s.children[index].set_weight(wa);
        s.children[index + 1].set_weight(sum - wa);
    }

    /// Chia đều mọi ô.
    pub fn equalize(&mut self) {
        fn reset(n: &mut Node) {
            n.set_weight(1.0);
            if let Node::Split(s) = n {
                s.children.iter_mut().for_each(reset);
            }
        }
        if let Some(r) = &mut self.root {
            reset(r);
        }
    }

    /// Chia đều riêng hai ô hai bên một khe.
    pub fn equalize_pair(&mut self, split: NodeId, index: usize) {
        if let Some(s) = self.find_split_mut(split) {
            if index + 1 < s.children.len() {
                let mid = (s.children[index].weight() + s.children[index + 1].weight()) / 2.0;
                s.children[index].set_weight(mid);
                s.children[index + 1].set_weight(mid);
            }
        }
    }

    /// Chuyển sang ô kế bên theo hướng `dir` (xem [`next_tile`]). Trả về `false` nếu không có ô nào
    /// ở hướng đó.
    pub fn focus_dir(&mut self, dir: Direction, area: Rect) -> bool {
        let Some(cur) = self.focused().map(|l| l.id) else {
            return false;
        };
        let lay = self.layout(area);
        match next_tile(&lay.tiles, cur, dir, &self.recent) {
            Some(id) => {
                self.set_focus(id);
                true
            }
            None => false,
        }
    }

    /// Đổi chỗ cửa sổ đang chọn (cả nhóm tab của ô) với ô kế bên theo hướng `dir`, đúng ô mà
    /// [`TileTree::focus_dir`] sẽ tới. Các ô giữ nguyên cỡ, chỉ đổi cửa sổ; ô đang chọn đi theo
    /// cửa sổ. Trả về `false` nếu không có ô nào ở hướng đó.
    pub fn swap_dir(&mut self, dir: Direction, area: Rect) -> bool {
        let Some(cur) = self.focused().map(|l| l.id) else {
            return false;
        };
        let lay = self.layout(area);
        let Some(next) = next_tile(&lay.tiles, cur, dir, &self.recent) else {
            return false;
        };
        self.swap_leaves(cur, next);
        self.set_focus(next);
        true
    }

    /// Đổi cỡ ô đang chọn bằng phím: dời một khe của nó `step` pixel theo hướng `dir`. Ưu tiên khe
    /// ở cạnh phía `dir` (ô nở ra); cạnh đó là mép vùng thì dời khe ở cạnh đối diện (ô co lại), để
    /// khe luôn đi theo mũi tên. Khe nằm trong nhóm gần ô nhất được chọn trước. Trả về `false` nếu
    /// không có khe nào theo chiều đó, hay khe đã chạm mức tối thiểu (`min_drag`).
    pub fn resize_dir(&mut self, dir: Direction, step: f32, area: Rect) -> bool {
        let Some(cur) = self.focused().map(|l| l.id) else {
            return false;
        };
        let (axis, forward) = match dir {
            Direction::Left => (Dir::Row, false),
            Direction::Right => (Dir::Row, true),
            Direction::Up => (Dir::Col, false),
            Direction::Down => (Dir::Col, true),
        };
        // Đi từ ô lên gốc, ghi các nhóm chia theo chiều `axis`: (nhóm, khe trước ô, khe sau ô).
        let mut groups = Vec::new();
        let mut node = cur;
        while let Some((pid, idx)) = self.parent_of(node) {
            let s = self.find_split(pid).expect("nhóm cha");
            if s.dir == axis {
                groups.push((pid, idx.checked_sub(1), (idx + 1 < s.children.len()).then_some(idx)));
            }
            node = pid;
        }
        // `own`: khe ở cạnh phía mũi tên; không thì cạnh đối diện.
        let pick = |own: bool| {
            groups.iter().find_map(|&(pid, before, after)| if forward == own { after } else { before }.map(|i| (pid, i)))
        };
        let Some((split, index)) = pick(true).or_else(|| pick(false)) else {
            return false;
        };
        let lay = self.layout(area);
        let Some(d) = lay.dividers.iter().find(|d| d.split == split && d.index == index) else {
            return false;
        };
        let at = match axis {
            Dir::Row => d.rect.x,
            Dir::Col => d.rect.y,
        } + self.params.gap / 2.0;
        let weights = |t: &Self| t.find_split(split).map(|s| (s.children[index].weight(), s.children[index + 1].weight()));
        let before = weights(self);
        self.drag_divider(split, index, if forward { at + step } else { at - step }, area);
        weights(self) != before
    }

    /// Chỗ thả khi đang kéo cửa sổ `win` tới điểm (`x`, `y`): vào giữa một ô là đổi chỗ với ô đó;
    /// sát mép một ô (một phần tư phía ngoài) là chia ô đó, cửa sổ vào nửa phía mép ấy. Ô nhỏ quá
    /// (mỗi nửa dưới `min_drag`) thì chỉ đổi chỗ được. `None`: con trỏ ở khe, ngoài vùng, hay ở chính
    /// ô của cửa sổ (trừ khi kéo một tab ra mép ô để tách thành ô riêng).
    pub fn drop_target(&self, win: WinId, x: f32, y: f32, area: Rect) -> Option<DropTarget> {
        let from = self.leaf_of(win)?;
        let lay = self.layout(area);
        let t = lay.tiles.iter().find(|t| {
            let r = t.rect;
            x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        })?;
        let r = t.rect;
        let (fx, fy) = ((x - r.x) / r.w.max(1.0), (y - r.y) / r.h.max(1.0));
        let (near, side) = [(fx, Direction::Left), (1.0 - fx, Direction::Right), (fy, Direction::Up), (1.0 - fy, Direction::Down)]
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("bốn mép");
        let Params { gap, min_drag, .. } = self.params;
        let (half_w, half_h) = ((r.w - gap) / 2.0, (r.h - gap) / 2.0);
        let fits = match side {
            Direction::Left | Direction::Right => half_w >= min_drag,
            Direction::Up | Direction::Down => half_h >= min_drag,
        };
        let side = (near < DROP_EDGE && fits).then_some(side);
        let tabs = self.find_leaf(from).map_or(0, |l| l.wins.len());
        if t.leaf == from && (side.is_none() || tabs < 2) {
            return None;
        }
        let rect = match side {
            None => r,
            Some(Direction::Left) => Rect::new(r.x, r.y, half_w, r.h),
            Some(Direction::Right) => Rect::new(r.x + r.w - half_w, r.y, half_w, r.h),
            Some(Direction::Up) => Rect::new(r.x, r.y, r.w, half_h),
            Some(Direction::Down) => Rect::new(r.x, r.y + r.h - half_h, r.w, half_h),
        };
        Some(DropTarget { leaf: t.leaf, side, rect })
    }

    /// Thả cửa sổ `win` vào chỗ `drop` (xem [`TileTree::drop_target`]): đổi chỗ với ô đó, hoặc rời
    /// ô của nó, chia ô đó và vào nửa phía `side`. Cửa sổ được chọn sau khi thả.
    pub fn apply_drop(&mut self, win: WinId, drop: DropTarget) -> bool {
        let Some(from) = self.leaf_of(win) else {
            return false;
        };
        if self.find_leaf(drop.leaf).is_none() {
            return false;
        }
        let Some(side) = drop.side else {
            let swapped = self.swap_leaves(from, drop.leaf);
            self.focus_window(win);
            return swapped;
        };
        if from == drop.leaf && self.find_leaf(from).is_some_and(|l| l.wins.len() < 2) {
            return false;
        }
        // Mã ô không đổi khi cây gom nhóm lại, nên `drop.leaf` vẫn đúng sau khi bỏ cửa sổ ra.
        self.remove(win);
        let (dir, before) = match side {
            Direction::Left => (Dir::Row, true),
            Direction::Right => (Dir::Row, false),
            Direction::Up => (Dir::Col, true),
            Direction::Down => (Dir::Col, false),
        };
        self.split_leaf_at(drop.leaf, win, dir, before);
        true
    }

    /// Đổi cửa sổ (cả nhóm tab) của hai ô cho nhau; ô giữ nguyên chỗ và cỡ.
    fn swap_leaves(&mut self, a: NodeId, b: NodeId) -> bool {
        if a == b {
            return false;
        }
        let (Some(la), Some(lb)) = (self.find_leaf(a).cloned(), self.find_leaf(b).cloned()) else {
            return false;
        };
        if let Some(l) = self.find_leaf_mut(a) {
            (l.wins, l.active) = (lb.wins, lb.active);
        }
        if let Some(l) = self.find_leaf_mut(b) {
            (l.wins, l.active) = (la.wins, la.active);
        }
        true
    }

    /// Chọn ô `id`, nhớ vào [`TileTree::recent`].
    fn set_focus(&mut self, id: NodeId) {
        self.focus = Some(id);
        self.recent.retain(|&r| r != id);
        self.recent.push(id);
        if self.recent.len() > RECENT {
            self.recent.remove(0);
        }
    }

    // ----- thêm cửa sổ -----

    fn insert_smart(&mut self, win: WinId, area: Rect) -> Placement {
        if self.root.is_none() {
            let id = self.alloc();
            self.root = Some(Node::Leaf(Leaf { id, wins: vec![win], active: win, weight: 1.0 }));
            self.set_focus(id);
            return Placement::First;
        }
        let lay = self.layout(area);
        let foc = self.focused().map(|l| l.id).expect("cây không trống");
        let mut cands = vec![(foc, lay.rect(foc).expect("ô có vị trí"))];
        let mut others: Vec<(NodeId, Rect)> =
            lay.tiles.iter().filter(|t| t.leaf != foc).map(|t| (t.leaf, t.rect)).collect();
        others.sort_by(|a, b| b.1.area().total_cmp(&a.1.area()));
        cands.extend(others);

        for (k, &(lid, r)) in cands.iter().enumerate() {
            for dir in pref_dirs(r) {
                if self.fits(r, dir) {
                    let beside = self.find_leaf(lid).expect("ô ứng viên").active;
                    self.split_leaf(lid, win, dir);
                    return Placement::Split { beside, dir, fallback: k > 0 };
                }
            }
        }
        let with = self.find_leaf(foc).expect("ô đang chọn").active;
        self.add_tab(foc, win);
        Placement::Tab { with }
    }

    fn master_shape(&self) -> MasterShape {
        match &self.root {
            None => MasterShape::Empty,
            Some(Node::Leaf(l)) => MasterShape::Single { leaf: l.id, win: l.active },
            Some(Node::Split(s)) if s.dir == Dir::Row && s.children.len() == 2 => match &s.children[1] {
                Node::Leaf(l) => MasterShape::StackLeaf(l.id),
                Node::Split(c)
                    if c.dir == Dir::Col && c.children.iter().all(|n| matches!(n, Node::Leaf(_))) =>
                {
                    MasterShape::StackCol(c.id)
                }
                Node::Split(_) => MasterShape::Other,
            },
            Some(Node::Split(_)) => MasterShape::Other,
        }
    }

    fn insert_master(&mut self, win: WinId, area: Rect) -> Placement {
        match self.master_shape() {
            MasterShape::Empty | MasterShape::Other => self.insert_smart(win, area),
            MasterShape::Single { leaf, win: beside } => {
                self.split_leaf(leaf, win, Dir::Row);
                if let Some(Node::Split(s)) = &mut self.root {
                    s.children[0].set_weight(1.4);
                    s.children[1].set_weight(1.0);
                }
                Placement::Split { beside, dir: Dir::Row, fallback: false }
            }
            MasterShape::StackLeaf(id) => {
                let r = self.layout(area).rect(id).expect("ô có vị trí");
                let beside = self.find_leaf(id).expect("ô cột phụ").active;
                if self.fits(r, Dir::Col) {
                    self.split_leaf(id, win, Dir::Col);
                    Placement::Split { beside, dir: Dir::Col, fallback: false }
                } else {
                    self.add_tab(id, win);
                    Placement::Tab { with: beside }
                }
            }
            MasterShape::StackCol(cid) => {
                let r = self.layout(area).rect(cid).expect("nhóm có vị trí");
                let Params { gap, min_w, min_h, .. } = self.params;
                let (n, last, avg) = {
                    let c = self.find_split(cid).expect("cột phụ");
                    let count = c.children.len();
                    let avg = c.children.iter().map(Node::weight).sum::<f32>() / count as f32;
                    (count + 1, c.children[count - 1].id(), avg)
                };
                let beside = self.find_leaf(last).expect("ô cuối cột phụ").active;
                let each = (r.h - gap * (n as f32 - 1.0)) / n as f32;
                if each >= min_h && r.w >= min_w {
                    let id = self.alloc();
                    let c = self.find_split_mut(cid).expect("cột phụ");
                    c.children.push(Node::Leaf(Leaf { id, wins: vec![win], active: win, weight: avg }));
                    self.set_focus(id);
                    Placement::Split { beside, dir: Dir::Col, fallback: false }
                } else {
                    self.add_tab(last, win);
                    Placement::Tab { with: beside }
                }
            }
        }
    }

    fn fits(&self, r: Rect, dir: Dir) -> bool {
        let p = &self.params;
        match dir {
            Dir::Row => (r.w - p.gap) / 2.0 >= p.min_w && r.h >= p.min_h,
            Dir::Col => (r.h - p.gap) / 2.0 >= p.min_h && r.w >= p.min_w,
        }
    }

    /// Chia ô `target`, cửa sổ mới vào bên phải (`Row`) hoặc bên dưới (`Col`).
    fn split_leaf(&mut self, target: NodeId, win: WinId, dir: Dir) -> NodeId {
        self.split_leaf_at(target, win, dir, false)
    }

    /// Chia ô `target`, cửa sổ mới vào bên phải / bên dưới, hoặc bên trái / bên trên nếu `before`.
    fn split_leaf_at(&mut self, target: NodeId, win: WinId, dir: Dir, before: bool) -> NodeId {
        let id = self.alloc();
        let mut leaf = Leaf { id, wins: vec![win], active: win, weight: 1.0 };
        let same_dir_parent = self
            .parent_of(target)
            .filter(|&(pid, _)| self.find_split(pid).map(|s| s.dir) == Some(dir));
        if let Some((pid, idx)) = same_dir_parent {
            // Nhóm cha đã chia cùng hướng: chen ô mới ngay cạnh, chia đôi phần của ô cũ.
            let p = self.find_split_mut(pid).expect("nhóm cha");
            let half = p.children[idx].weight() / 2.0;
            p.children[idx].set_weight(half);
            leaf.weight = half;
            p.children.insert(if before { idx } else { idx + 1 }, Node::Leaf(leaf));
        } else {
            // Thay ô cũ bằng một nhóm mới chứa ô cũ và ô mới.
            let sid = self.alloc();
            self.replace_node(target, |mut old| {
                let weight = old.weight();
                old.set_weight(1.0);
                let children = if before { vec![Node::Leaf(leaf), old] } else { vec![old, Node::Leaf(leaf)] };
                Node::Split(Split { id: sid, dir, weight, children })
            });
        }
        self.set_focus(id);
        id
    }

    fn add_tab(&mut self, leaf: NodeId, win: WinId) {
        if let Some(l) = self.find_leaf_mut(leaf) {
            l.wins.push(win);
            l.active = win;
        }
        self.set_focus(leaf);
    }

    /// Nhóm `pid` chỉ còn một con: bỏ nhóm, đưa con lên thay chỗ.
    fn collapse(&mut self, pid: NodeId) {
        let grand = self.parent_of(pid);
        let flatten = match (grand, self.find_split(pid)) {
            (Some((gid, _)), Some(p)) => {
                let gdir = self.find_split(gid).map(|g| g.dir);
                matches!(&p.children[0], Node::Split(inner) if Some(inner.dir) == gdir)
            }
            _ => false,
        };
        match (flatten, grand) {
            // Con là nhóm cùng hướng với ông: trải các cháu thẳng vào nhóm ông.
            (true, Some((gid, gidx))) => {
                let g = self.find_split_mut(gid).expect("nhóm ông");
                let Node::Split(mut p) = g.children.remove(gidx) else { unreachable!() };
                let Some(Node::Split(inner)) = p.children.pop() else { unreachable!() };
                let sum: f32 = inner.children.iter().map(Node::weight).sum();
                for (k, mut c) in inner.children.into_iter().enumerate() {
                    c.set_weight(c.weight() / sum * p.weight);
                    g.children.insert(gidx + k, c);
                }
            }
            _ => self.replace_node(pid, |old| match old {
                Node::Split(mut p) => {
                    let mut only = p.children.pop().expect("còn một con");
                    only.set_weight(p.weight);
                    only
                }
                leaf => leaf,
            }),
        }
    }

    // ----- tìm kiếm trong cây -----

    fn alloc(&mut self) -> NodeId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn leaf_of(&self, win: WinId) -> Option<NodeId> {
        self.leaves().iter().find(|l| l.wins.contains(&win)).map(|l| l.id)
    }

    fn find_leaf(&self, id: NodeId) -> Option<&Leaf> {
        self.leaves().into_iter().find(|l| l.id == id)
    }

    fn find_leaf_mut(&mut self, id: NodeId) -> Option<&mut Leaf> {
        self.root.as_mut().and_then(|r| leaf_mut(r, id))
    }

    fn find_split(&self, id: NodeId) -> Option<&Split> {
        self.root.as_ref().and_then(|r| split_ref(r, id))
    }

    fn find_split_mut(&mut self, id: NodeId) -> Option<&mut Split> {
        self.root.as_mut().and_then(|r| split_mut(r, id))
    }

    fn parent_of(&self, id: NodeId) -> Option<(NodeId, usize)> {
        self.root.as_ref().and_then(|r| parent(r, id))
    }

    fn replace_node(&mut self, id: NodeId, f: impl FnOnce(Node) -> Node) {
        if self.root.as_ref().map(Node::id) == Some(id) {
            let old = self.root.take().expect("gốc");
            self.root = Some(f(old));
        } else if let Some((pid, idx)) = self.parent_of(id) {
            let p = self.find_split_mut(pid).expect("nhóm cha");
            let placeholder = Node::Leaf(Leaf { id: 0, wins: Vec::new(), active: 0, weight: 0.0 });
            let old = std::mem::replace(&mut p.children[idx], placeholder);
            p.children[idx] = f(old);
        }
    }
}

/// Ô kế bên ô `cur` theo hướng `dir`, như i3/sway: chỉ xét ô nằm hẳn về phía đó và có cạnh chung
/// với ô đang chọn (chồng lên nhau theo chiều vuông góc), lấy ô có cạnh gần nhất. Nhiều ô sát cạnh
/// như nhau thì lấy ô vừa chọn gần đây nhất (`recent`, gần đây nhất ở cuối), rồi ô nằm trên đường
/// giữa của ô đang chọn, rồi ô có cạnh chung dài nhất.
///
/// Trước đây chọn theo khoảng cách giữa hai tâm, phạt nặng độ lệch tâm: ô rộng vắt qua hai cột
/// (ô bên cạnh nở ra sau khi đóng cửa sổ ở giữa) thua ô xa hơn nhưng thẳng tâm, nên không bao giờ
/// tới được bằng mũi tên.
pub fn next_tile(tiles: &[Tile], cur: NodeId, dir: Direction, recent: &[NodeId]) -> Option<NodeId> {
    /// Sai số làm tròn (pixel logic).
    const EPS: f32 = 0.5;
    let a = tiles.iter().find(|t| t.leaf == cur)?.rect;
    // Khoảng (đầu, cuối) theo chiều vuông góc với hướng đi.
    let across = |r: Rect| match dir {
        Direction::Left | Direction::Right => (r.y, r.y + r.h),
        Direction::Up | Direction::Down => (r.x, r.x + r.w),
    };
    // Khoảng trống từ cạnh ô đang chọn tới cạnh gần của ô `r` theo hướng đi (âm: không nằm hẳn về phía đó).
    let gap = |r: Rect| match dir {
        Direction::Right => r.x - (a.x + a.w),
        Direction::Left => a.x - (r.x + r.w),
        Direction::Down => r.y - (a.y + a.h),
        Direction::Up => a.y - (r.y + r.h),
    };
    let (lo, hi) = across(a);
    let mid = (lo + hi) / 2.0;
    struct Cand {
        leaf: NodeId,
        gap: f32,
        overlap: f32,
        on_mid: bool,
        off_mid: f32,
        recency: Option<usize>,
    }
    let cands: Vec<Cand> = tiles
        .iter()
        .filter(|t| t.leaf != cur)
        .filter_map(|t| {
            let (tlo, thi) = across(t.rect);
            let overlap = thi.min(hi) - tlo.max(lo);
            let g = gap(t.rect);
            (g >= -EPS && overlap > EPS).then(|| Cand {
                leaf: t.leaf,
                gap: g,
                overlap,
                on_mid: tlo <= mid && mid <= thi,
                off_mid: ((tlo + thi) / 2.0 - mid).abs(),
                recency: recent.iter().rposition(|&r| r == t.leaf),
            })
        })
        .collect();
    let nearest = cands.iter().map(|c| c.gap).fold(f32::INFINITY, f32::min);
    cands
        .into_iter()
        .filter(|c| c.gap <= nearest + EPS)
        .max_by(|x, y| {
            x.recency
                .cmp(&y.recency)
                .then(x.on_mid.cmp(&y.on_mid))
                .then(x.overlap.total_cmp(&y.overlap))
                .then(y.off_mid.total_cmp(&x.off_mid))
        })
        .map(|c| c.leaf)
}

fn pref_dirs(r: Rect) -> [Dir; 2] {
    if r.w >= r.h { [Dir::Row, Dir::Col] } else { [Dir::Col, Dir::Row] }
}

fn walk(n: &Node, r: Rect, gap: f32, out: &mut Layout) {
    out.rects.insert(n.id(), r);
    match n {
        Node::Leaf(l) => out.tiles.push(Tile { leaf: l.id, rect: r }),
        Node::Split(s) => {
            let count = s.children.len();
            let along = match s.dir {
                Dir::Row => r.w,
                Dir::Col => r.h,
            };
            let len = (along - gap * (count as f32 - 1.0)).max(0.0);
            let sum: f32 = s.children.iter().map(Node::weight).sum();
            let mut pos = match s.dir {
                Dir::Row => r.x,
                Dir::Col => r.y,
            };
            for (i, c) in s.children.iter().enumerate() {
                let l = if sum > 0.0 { len * c.weight() / sum } else { len / count as f32 };
                let cr = match s.dir {
                    Dir::Row => Rect::new(pos, r.y, l, r.h),
                    Dir::Col => Rect::new(r.x, pos, r.w, l),
                };
                walk(c, cr, gap, out);
                pos += l;
                if let Some(next) = s.children.get(i + 1) {
                    let ratio = c.weight() / (c.weight() + next.weight());
                    let dr = match s.dir {
                        Dir::Row => Rect::new(pos, r.y, gap, r.h),
                        Dir::Col => Rect::new(r.x, pos, r.w, gap),
                    };
                    out.dividers.push(Divider { split: s.id, index: i, dir: s.dir, rect: dr, ratio });
                    pos += gap;
                }
            }
        }
    }
}

fn leaf_mut(n: &mut Node, id: NodeId) -> Option<&mut Leaf> {
    match n {
        Node::Leaf(l) => {
            if l.id == id { Some(l) } else { None }
        }
        Node::Split(s) => s.children.iter_mut().find_map(|c| leaf_mut(c, id)),
    }
}

fn split_ref(n: &Node, id: NodeId) -> Option<&Split> {
    match n {
        Node::Leaf(_) => None,
        Node::Split(s) => {
            if s.id == id { Some(s) } else { s.children.iter().find_map(|c| split_ref(c, id)) }
        }
    }
}

fn split_mut(n: &mut Node, id: NodeId) -> Option<&mut Split> {
    match n {
        Node::Leaf(_) => None,
        Node::Split(s) => {
            if s.id == id { Some(s) } else { s.children.iter_mut().find_map(|c| split_mut(c, id)) }
        }
    }
}

fn parent(n: &Node, id: NodeId) -> Option<(NodeId, usize)> {
    let Node::Split(s) = n else { return None };
    for (i, c) in s.children.iter().enumerate() {
        if c.id() == id {
            return Some((s.id, i));
        }
        if let Some(found) = parent(c, id) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vùng Desktop 2 của laptop 1280×800, trừ thanh bar 34 px và lề 8 px.
    const LAPTOP: Rect = Rect::new(8.0, 42.0, 1264.0, 750.0);
    /// Màn rộng 1720×720.
    const WIDE: Rect = Rect::new(8.0, 42.0, 1704.0, 670.0);

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.5
    }

    #[test]
    fn first_window_fills_area() {
        let mut t = TileTree::default();
        assert_eq!(t.insert(1, Policy::Smart, LAPTOP), Placement::First);
        let lay = t.layout(LAPTOP);
        assert_eq!(lay.tiles.len(), 1);
        assert_eq!(lay.tiles[0].rect, LAPTOP);
    }

    #[test]
    fn smart_splits_along_longer_side() {
        let mut t = TileTree::default();
        t.insert(1, Policy::Smart, LAPTOP);
        // Vùng nằm ngang: cửa sổ thứ hai vào bên phải.
        assert_eq!(
            t.insert(2, Policy::Smart, LAPTOP),
            Placement::Split { beside: 1, dir: Dir::Row, fallback: false }
        );
        // Nửa phải là ô đứng: cửa sổ thứ ba vào bên dưới nó.
        assert_eq!(
            t.insert(3, Policy::Smart, LAPTOP),
            Placement::Split { beside: 2, dir: Dir::Col, fallback: false }
        );
        let lay = t.layout(LAPTOP);
        let r1 = lay.rect(t.leaves()[0].id).unwrap();
        assert!(approx(r1.w, (LAPTOP.w - 8.0) / 2.0));
        assert!(approx(r1.h, LAPTOP.h));
        assert_eq!(lay.dividers.len(), 2);
    }

    #[test]
    fn never_creates_tiles_below_minimum() {
        for area in [LAPTOP, WIDE] {
            let mut t = TileTree::default();
            let mut tabs = 0;
            for w in 1..=14 {
                if let Placement::Tab { .. } = t.insert(w, Policy::Smart, area) {
                    tabs += 1;
                }
            }
            assert_eq!(t.len(), 14);
            assert!(tabs > 0, "phải có lúc hết chỗ và chuyển sang tab");
            let p = t.params;
            for tile in t.layout(area).tiles {
                assert!(tile.rect.w >= p.min_w - 0.5 && tile.rect.h >= p.min_h - 0.5, "{tile:?}");
            }
        }
    }

    #[test]
    fn fallback_splits_largest_tile() {
        let mut t = TileTree::default();
        for w in 1..=4 {
            t.insert(w, Policy::Smart, LAPTOP);
        }
        // Ô đang chọn (cửa sổ 4) đã nhỏ; ô lớn nhất là ô đứng của cửa sổ 1 bên trái,
        // nên nó được chia trên/dưới.
        assert_eq!(
            t.insert(5, Policy::Smart, LAPTOP),
            Placement::Split { beside: 1, dir: Dir::Col, fallback: true }
        );
    }

    #[test]
    fn removing_collapses_and_neighbor_fills() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, LAPTOP);
        }
        assert!(t.remove(3));
        let lay = t.layout(LAPTOP);
        assert_eq!(lay.tiles.len(), 2);
        // Cửa sổ 2 lấy lại cả chiều cao, cây quay về một nhóm Row.
        let r2 = lay.rect(t.leaves()[1].id).unwrap();
        assert!(approx(r2.h, LAPTOP.h));
        assert!(matches!(t.root(), Some(Node::Split(s)) if s.dir == Dir::Row && s.children.len() == 2));
        assert!(t.remove(1));
        assert!(t.remove(2));
        assert!(t.is_empty());
        assert!(!t.remove(2));
    }

    #[test]
    fn collapse_flattens_same_direction() {
        let mut t = TileTree::default();
        for w in 1..=4 {
            t.insert(w, Policy::Smart, WIDE);
        }
        // WIDE: 1 | 2 | (3 / 4). Bỏ 3 rồi 4 thì còn đúng một nhóm Row phẳng.
        t.remove(3);
        t.remove(4);
        match t.root() {
            Some(Node::Split(s)) => {
                assert_eq!(s.dir, Dir::Row);
                assert!(s.children.iter().all(|c| matches!(c, Node::Leaf(_))));
            }
            other => panic!("cây không như mong đợi: {other:?}"),
        }
    }

    #[test]
    fn drag_changes_ratio_and_respects_minimum() {
        let mut t = TileTree::default();
        t.insert(1, Policy::Smart, LAPTOP);
        t.insert(2, Policy::Smart, LAPTOP);
        let d = t.layout(LAPTOP).dividers[0];
        assert!(approx(d.ratio, 0.5));
        // Kéo khe tới 30% chiều rộng.
        let target = LAPTOP.x + (LAPTOP.w - 8.0) * 0.3 + 4.0;
        t.drag_divider(d.split, 0, target, LAPTOP);
        let d = t.layout(LAPTOP).dividers[0];
        assert!((d.ratio - 0.3).abs() < 0.01, "ratio = {}", d.ratio);
        // Kéo sát mép trái: ô trái vẫn giữ 120 px.
        t.drag_divider(d.split, 0, LAPTOP.x, LAPTOP);
        let r1 = t.layout(LAPTOP).rect(t.leaves()[0].id).unwrap();
        assert!(approx(r1.w, 120.0), "w = {}", r1.w);
    }

    #[test]
    fn dividers_sit_exactly_in_the_gaps() {
        // Compositor dò khe dưới con trỏ bằng `Divider::rect`, nên khe phải nằm đúng giữa hai ô.
        let mut t = TileTree::default();
        for w in 1..=4 {
            t.insert(w, Policy::Smart, LAPTOP);
        }
        let lay = t.layout(LAPTOP);
        assert_eq!(lay.dividers.len(), 3);
        for d in &lay.dividers {
            let s = match t.root() {
                Some(root) => find(root, d.split).expect("nhóm của khe"),
                None => panic!("cây trống"),
            };
            let a = lay.rect(s.children[d.index].id()).unwrap();
            let b = lay.rect(s.children[d.index + 1].id()).unwrap();
            match d.dir {
                Dir::Row => {
                    assert!(approx(d.rect.x, a.x + a.w) && approx(d.rect.x + d.rect.w, b.x), "{d:?}");
                    assert!(approx(d.rect.w, t.params.gap) && approx(d.rect.h, a.h));
                }
                Dir::Col => {
                    assert!(approx(d.rect.y, a.y + a.h) && approx(d.rect.y + d.rect.h, b.y), "{d:?}");
                    assert!(approx(d.rect.h, t.params.gap) && approx(d.rect.w, a.w));
                }
            }
        }

        fn find(n: &Node, id: NodeId) -> Option<&Split> {
            match n {
                Node::Leaf(_) => None,
                Node::Split(s) if s.id == id => Some(s),
                Node::Split(s) => s.children.iter().find_map(|c| find(c, id)),
            }
        }
    }

    #[test]
    fn dragged_ratio_survives_unrelated_close() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, LAPTOP);
        }
        let d = t.layout(LAPTOP).dividers[0];
        t.drag_divider(d.split, 0, LAPTOP.x + 400.0, LAPTOP);
        let before = t.layout(LAPTOP).rect(t.leaves()[0].id).unwrap().w;
        t.remove(3);
        let after = t.layout(LAPTOP).rect(t.leaves()[0].id).unwrap().w;
        assert!(approx(before, after), "{before} != {after}");
    }

    #[test]
    fn master_stack_shape() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::MasterStack, LAPTOP);
        }
        let Some(Node::Split(root)) = t.root() else { panic!("gốc phải là nhóm") };
        assert_eq!(root.dir, Dir::Row);
        assert!(approx(root.children[0].weight(), 1.4));
        assert!(matches!(&root.children[1], Node::Split(c) if c.dir == Dir::Col && c.children.len() == 2));
        // Cột phụ đầy thì thành tab.
        let mut placements = Vec::new();
        for w in 4..=6 {
            placements.push(t.insert(w, Policy::MasterStack, LAPTOP));
        }
        assert!(placements.iter().any(|p| matches!(p, Placement::Tab { .. })));
    }

    #[test]
    fn tabs_inside_a_tile() {
        let params = Params { min_w: 2000.0, ..Params::default() };
        let mut t = TileTree::new(params);
        t.insert(1, Policy::Smart, LAPTOP);
        assert_eq!(t.insert(2, Policy::Smart, LAPTOP), Placement::Tab { with: 1 });
        assert_eq!(t.focused_window(), Some(2));
        assert!(t.focus_window(1));
        assert_eq!(t.focused_window(), Some(1));
        t.remove(1);
        assert_eq!(t.focused_window(), Some(2));
        assert_eq!(t.leaves().len(), 1);
    }

    #[test]
    fn focus_moves_by_direction() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, LAPTOP);
        }
        assert_eq!(t.focused_window(), Some(3));
        assert!(t.focus_dir(Direction::Up, LAPTOP));
        assert_eq!(t.focused_window(), Some(2));
        assert!(t.focus_dir(Direction::Left, LAPTOP));
        assert_eq!(t.focused_window(), Some(1));
        assert!(!t.focus_dir(Direction::Left, LAPTOP));
    }

    /// Màn 2560×1440 ở tỉ lệ 133% (1920×1080 logic), trừ thanh bar và lề.
    const QHD_133: Rect = Rect::new(6.0, 40.0, 1908.0, 1034.0);

    /// Từ ô `start`, các ô đi tới được bằng mũi tên.
    fn reachable(t: &TileTree, area: Rect, start: NodeId) -> Vec<NodeId> {
        let mut seen = vec![start];
        let mut todo = vec![start];
        while let Some(id) = todo.pop() {
            for d in [Direction::Left, Direction::Right, Direction::Up, Direction::Down] {
                let mut c = t.clone();
                c.focus_leaf(id);
                if c.focus_dir(d, area) {
                    let to = c.focused().unwrap().id;
                    if !seen.contains(&to) {
                        seen.push(to);
                        todo.push(to);
                    }
                }
            }
        }
        seen
    }

    #[test]
    fn arrows_reach_a_wide_tile_left_by_a_closed_window() {
        // Mở 5 cửa sổ, đóng cửa sổ đầu, mở thêm 3: ô của cửa sổ 4 nằm vắt qua hai cột, dưới nó là
        // 5 và 100, trên nó là 101 và 102. Trước đây mũi tên nhảy vọt qua nó (chọn ô thẳng tâm).
        let mut t = TileTree::default();
        for w in 1..=5 {
            t.insert(w, Policy::Smart, QHD_133);
        }
        t.remove(1);
        for w in 100..103 {
            t.insert(w, Policy::Smart, QHD_133);
        }
        t.focus_window(5);
        assert!(t.focus_dir(Direction::Up, QHD_133));
        assert_eq!(t.focused_window(), Some(4), "lên: ô sát trên, không nhảy qua");
        t.focus_window(101);
        assert!(t.focus_dir(Direction::Down, QHD_133));
        assert_eq!(t.focused_window(), Some(4));
        for leaf in t.leaves() {
            assert_eq!(reachable(&t, QHD_133, leaf.id).len(), t.leaves().len(), "từ ô {} tới được mọi ô", leaf.id);
        }
    }

    #[test]
    fn arrows_go_back_where_they_came_from() {
        // Ô 4 rộng, dưới nó hai ô 5 và 100: từ 100 lên rồi xuống thì về 100 (không về 5).
        let mut t = TileTree::default();
        for w in 1..=5 {
            t.insert(w, Policy::Smart, QHD_133);
        }
        t.remove(1);
        for w in 100..103 {
            t.insert(w, Policy::Smart, QHD_133);
        }
        for start in [5, 100] {
            t.focus_window(start);
            assert!(t.focus_dir(Direction::Up, QHD_133));
            assert_eq!(t.focused_window(), Some(4));
            assert!(t.focus_dir(Direction::Down, QHD_133));
            assert_eq!(t.focused_window(), Some(start));
        }
    }

    #[test]
    fn arrows_reach_every_tile_after_closing_any_window() {
        for area in [LAPTOP, WIDE, QHD_133] {
            for n in 2..=8 {
                for close in 1..=n {
                    for more in 0..=4 {
                        let mut t = TileTree::default();
                        for w in 1..=n {
                            t.insert(w, Policy::Smart, area);
                        }
                        t.remove(close);
                        for w in 100..100 + more {
                            t.insert(w, Policy::Smart, area);
                        }
                        let all = t.leaves().len();
                        for leaf in t.leaves() {
                            assert_eq!(reachable(&t, area, leaf.id).len(), all, "mở {n}, đóng {close}, mở thêm {more}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn equalize_resets_weights() {
        let mut t = TileTree::default();
        t.insert(1, Policy::MasterStack, LAPTOP);
        t.insert(2, Policy::MasterStack, LAPTOP);
        t.equalize();
        assert!(approx(t.layout(LAPTOP).dividers[0].ratio, 0.5));
    }

    #[test]
    fn desktop1_tabs() {
        let mut d = Tabs::new();
        d.add(1);
        d.add(2);
        d.add(3);
        assert_eq!(d.list(), &[1, 2, 3]);
        assert!(d.activate(1));
        d.add(4); // mở ngay sau tab đang mở
        assert_eq!(d.list(), &[1, 4, 2, 3]);
        d.cycle(1);
        assert_eq!(d.active(), Some(2));
        d.cycle(-3);
        assert_eq!(d.active(), Some(3));
        d.remove(3); // tab cuối: lùi sang trái
        assert_eq!(d.active(), Some(2));
        d.remove(1);
        d.remove(4);
        d.remove(2);
        assert_eq!(d.active(), None);
        assert!(d.is_empty());
    }

    /// Vị trí đang hiện của cửa sổ `win` (ô chứa nó).
    fn rect_of(t: &TileTree, win: WinId, area: Rect) -> Rect {
        let leaf = t.leaves().iter().find(|l| l.wins.contains(&win)).map(|l| l.id).expect("cửa sổ có ô");
        t.layout(area).rect(leaf).expect("ô có vị trí")
    }

    /// Tâm của vùng `r`.
    fn mid(r: Rect) -> (f32, f32) {
        r.center()
    }

    #[test]
    fn swap_moves_the_window_and_keeps_the_tile_sizes() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, LAPTOP); // 1 | (2 / 3)
        }
        // Vừa ở ô 2 rồi sang ô 1: mũi tên phải về ô 2 (ô vừa ở), không phải ô 3.
        t.focus_window(2);
        t.focus_window(1);
        let left = rect_of(&t, 1, LAPTOP);
        let top_right = rect_of(&t, 2, LAPTOP);
        assert!(!t.swap_dir(Direction::Left, LAPTOP), "không có ô bên trái");
        assert!(t.swap_dir(Direction::Right, LAPTOP));
        assert_eq!(rect_of(&t, 1, LAPTOP), top_right, "cửa sổ 1 sang ô của 2");
        assert_eq!(rect_of(&t, 2, LAPTOP), left);
        assert_eq!(t.focused_window(), Some(1), "ô đang chọn đi theo cửa sổ");
        // Đi tiếp xuống rồi quay lại: cửa sổ 1 về ô trái như cũ.
        assert!(t.swap_dir(Direction::Down, LAPTOP));
        assert_eq!(t.focused_window(), Some(1));
        assert!(t.swap_dir(Direction::Left, LAPTOP));
        assert_eq!(rect_of(&t, 1, LAPTOP), left);
    }

    #[test]
    fn swap_carries_the_whole_tab_group() {
        let params = Params { min_w: 600.0, min_h: 600.0, ..Params::default() };
        let mut t = TileTree::new(params);
        t.insert(1, Policy::Smart, WIDE);
        t.insert(2, Policy::Smart, WIDE); // 1 | 2
        t.insert(3, Policy::Smart, WIDE); // hết chỗ: 3 thành tab cạnh 2
        assert_eq!(t.leaves().len(), 2);
        assert!(t.swap_dir(Direction::Left, WIDE));
        let leaves = t.leaves();
        assert_eq!(leaves[0].wins, vec![2, 3]);
        assert_eq!(leaves[0].active, 3);
        assert_eq!(leaves[1].wins, vec![1]);
    }

    #[test]
    fn keyboard_resize_moves_the_divider_along_the_arrow() {
        let mut t = TileTree::default();
        t.insert(1, Policy::Smart, LAPTOP);
        t.insert(2, Policy::Smart, LAPTOP); // 1 | 2, ô 2 đang chọn
        let ratio = |t: &TileTree| t.layout(LAPTOP).dividers[0].ratio;
        assert!(approx(ratio(&t), 0.5));
        // Ô bên phải không có khe bên phải: dời khe bên trái của nó, sang phải (ô co lại).
        assert!(t.resize_dir(Direction::Right, 63.0, LAPTOP));
        assert!(ratio(&t) > 0.55);
        assert!(t.resize_dir(Direction::Left, 63.0, LAPTOP));
        assert!((ratio(&t) - 0.5).abs() < 0.01);
        // Ô bên trái: khe bên phải của nó, ô nở ra.
        t.focus_window(1);
        assert!(t.resize_dir(Direction::Left, 63.0, LAPTOP));
        assert!(ratio(&t) < 0.45);
        // Không có khe ngang nào.
        assert!(!t.resize_dir(Direction::Up, 63.0, LAPTOP));
        // Chạm mức tối thiểu thì thôi.
        for _ in 0..20 {
            t.resize_dir(Direction::Left, 63.0, LAPTOP);
        }
        assert!(!t.resize_dir(Direction::Left, 63.0, LAPTOP));
        assert!(rect_of(&t, 1, LAPTOP).w >= t.params.min_drag - 0.5);
    }

    #[test]
    fn keyboard_resize_picks_the_nearest_group() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, LAPTOP); // 1 | (2 / 3)
        }
        t.focus_window(2);
        let h2 = rect_of(&t, 2, LAPTOP).h;
        let w1 = rect_of(&t, 1, LAPTOP).w;
        assert!(t.resize_dir(Direction::Down, 50.0, LAPTOP));
        assert!(approx(rect_of(&t, 2, LAPTOP).h, h2 + 50.0), "khe giữa 2 và 3 xuống 50 px");
        assert!(approx(rect_of(&t, 1, LAPTOP).w, w1), "cột trái không đổi");
        assert!(t.resize_dir(Direction::Right, 50.0, LAPTOP));
        assert!(approx(rect_of(&t, 1, LAPTOP).w, w1 + 50.0), "khe giữa hai cột sang phải");
    }

    #[test]
    fn drop_in_the_middle_swaps_and_near_an_edge_splits() {
        let mut t = TileTree::default();
        t.insert(1, Policy::Smart, LAPTOP);
        t.insert(2, Policy::Smart, LAPTOP); // 1 | 2
        let r2 = rect_of(&t, 2, LAPTOP);
        let (cx, cy) = mid(r2);
        // Thả vào chính ô của nó: không làm gì.
        let (lx, ly) = mid(rect_of(&t, 1, LAPTOP));
        assert_eq!(t.drop_target(1, lx, ly, LAPTOP), None);
        // Thả giữa ô 2: đổi chỗ, khung xem trước là cả ô.
        let d = t.drop_target(1, cx, cy, LAPTOP).expect("đổi chỗ");
        assert_eq!((d.side, d.rect), (None, r2));
        // Thả sát mép dưới ô 2: chia ô 2, cửa sổ 1 vào nửa dưới.
        let d = t.drop_target(1, cx, r2.y + r2.h - 10.0, LAPTOP).expect("chia");
        assert_eq!(d.side, Some(Direction::Down));
        assert!(approx(d.rect.h, (r2.h - 8.0) / 2.0) && approx(d.rect.y + d.rect.h, r2.y + r2.h));
        assert!(t.apply_drop(1, d));
        // 1 rời cột trái, 2 chiếm cả hàng trên, 1 ở dưới; cửa sổ 1 đang chọn.
        let (a, b) = (rect_of(&t, 2, LAPTOP), rect_of(&t, 1, LAPTOP));
        assert!(approx(a.w, LAPTOP.w) && approx(b.w, LAPTOP.w) && b.y > a.y);
        assert_eq!(t.focused_window(), Some(1));
        // Ở khe giữa hai ô: không thả được.
        let gap_y = a.y + a.h + 4.0;
        assert_eq!(t.drop_target(1, a.x + 50.0, gap_y, LAPTOP), None);
        // Giữa ô: đổi chỗ.
        let (cx, cy) = mid(a);
        let d = t.drop_target(1, cx, cy, LAPTOP).unwrap();
        assert!(t.apply_drop(1, d));
        assert!(rect_of(&t, 1, LAPTOP).y < rect_of(&t, 2, LAPTOP).y);
    }

    #[test]
    fn drop_on_the_left_edge_puts_the_window_first() {
        let mut t = TileTree::default();
        for w in 1..=3 {
            t.insert(w, Policy::Smart, WIDE); // 1 | 2 | (3) …
        }
        let r1 = rect_of(&t, 1, WIDE);
        let d = t.drop_target(3, r1.x + 5.0, r1.y + r1.h / 2.0, WIDE).unwrap();
        assert_eq!(d.side, Some(Direction::Left));
        assert!(t.apply_drop(3, d));
        let x = |w| rect_of(&t, w, WIDE).x;
        assert!(x(3) < x(1), "3 nằm bên trái 1");
    }

    #[test]
    fn dragging_a_tab_to_the_edge_of_its_own_tile_tears_it_off() {
        let params = Params { min_w: 2000.0, ..Params::default() };
        let mut t = TileTree::new(params);
        t.insert(1, Policy::Smart, LAPTOP);
        t.insert(2, Policy::Smart, LAPTOP); // tab trong cùng ô
        let r = rect_of(&t, 2, LAPTOP);
        let (cx, cy) = mid(r);
        assert_eq!(t.drop_target(2, cx, cy, LAPTOP), None, "giữa chính ô của nó");
        let d = t.drop_target(2, r.x + r.w - 5.0, cy, LAPTOP).expect("tách tab");
        assert!(t.apply_drop(2, d));
        assert_eq!(t.leaves().len(), 2);
        assert!(rect_of(&t, 2, LAPTOP).x > rect_of(&t, 1, LAPTOP).x);
        // Ô chỉ có một cửa sổ: kéo ra mép chính nó không làm gì.
        let r = rect_of(&t, 2, LAPTOP);
        assert_eq!(t.drop_target(2, r.x + r.w - 5.0, r.y + r.h / 2.0, LAPTOP), None);
    }

    #[test]
    fn tiny_tiles_only_swap() {
        let params = Params { min_drag: 1000.0, ..Params::default() };
        let mut t = TileTree::new(params);
        t.insert(1, Policy::Smart, LAPTOP);
        t.insert(2, Policy::Smart, LAPTOP);
        let r2 = rect_of(&t, 2, LAPTOP);
        let d = t.drop_target(1, r2.x + r2.w - 5.0, r2.y + r2.h / 2.0, LAPTOP).unwrap();
        assert_eq!(d.side, None, "nửa ô sẽ nhỏ hơn mức tối thiểu");
    }
}
