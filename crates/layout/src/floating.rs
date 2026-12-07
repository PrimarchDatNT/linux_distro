//! Desktop 3: cửa sổ tự do, đặt đâu cũng được, chồng lên nhau như KDE.
//!
//! [`Floating`] giữ vị trí, cỡ và thứ tự chồng của từng cửa sổ; compositor lo việc kéo thả và báo
//! cỡ cho app. Toạ độ là pixel logic nguyên, tính trên cả màn hình (giống vùng `area` truyền vào).
//! Mỗi cửa sổ ở đây là một *khung*: compositor tự trừ phần thanh tiêu đề nó vẽ khi báo cỡ cho app.
//!
//! - App mới mở tự chọn cỡ; lần đầu app vẽ xong ([`Floating::committed`]) mới đặt cửa sổ vào chỗ
//!   ít đè lên cửa sổ khác nhất (giữa vùng nếu còn trống).
//! - Kéo mép trái hoặc mép trên để đổi cỡ thì mép đối diện đứng yên tới khi app vẽ xong cỡ mới.
//! - Cửa sổ có thể được xếp vào một ô cố định của vùng ([`Snap`]): phóng to, nửa trái/phải, một
//!   phần tư. Ô tính lại theo vùng mỗi lần (vùng đổi thì ô đổi theo); bỏ xếp thì về chỗ và cỡ cũ.
//! - Giữ Shift kéo một cửa sổ thì chia đôi màn hình như KDE ([`Floating::split_target`]): cửa sổ
//!   vào nửa có con trỏ, cửa sổ dưới con trỏ sang nửa kia. Thả lên cửa sổ đang xếp nửa thì chia đôi
//!   nửa đó. Các cửa sổ vẫn tự do (chồng lên nhau được), kéo đi thì về cỡ cũ.

use std::collections::HashMap;

use crate::{Direction, WinId};

/// Hình chữ nhật pixel logic nguyên.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Geo {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Geo {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Phần nằm trong `o`; `None` nếu không chồng lên nhau.
    pub fn intersect(&self, o: &Geo) -> Option<Geo> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        (r > x && b > y).then(|| Geo::new(x, y, r - x, b - y))
    }

    /// Diện tích phần chồng lên nhau.
    pub fn overlap(&self, o: &Geo) -> i64 {
        let w = (self.right().min(o.right()) - self.x.max(o.x)).max(0) as i64;
        let h = (self.bottom().min(o.bottom()) - self.y.max(o.y)).max(0) as i64;
        w * h
    }
}

/// Ô cố định trong vùng mà một cửa sổ có thể được xếp vào.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Snap {
    Maximized,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// Một khung cố định không trùng ô nào ở trên (giữ Shift thả chia đôi trên màn hình dọc, hay chia
    /// một phần tư, xem [`Floating::split_target`]).
    Rect(Geo),
}

impl Snap {
    /// Ô có tên trùng khung `g` của vùng `area`, không thì `Rect(g)`.
    pub fn of_rect(g: Geo, area: Geo) -> Snap {
        use Snap::*;
        [Maximized, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight].into_iter().find(|s| s.rect(area) == g).unwrap_or(Rect(g))
    }

    /// Vị trí và cỡ của ô trong vùng `area`.
    pub fn rect(self, area: Geo) -> Geo {
        let lw = area.w / 2;
        let th = area.h / 2;
        let (l, r) = ((area.x, lw), (area.x + lw, area.w - lw));
        let (t, b) = ((area.y, th), (area.y + th, area.h - th));
        let g = |(x, w): (i32, i32), (y, h): (i32, i32)| Geo::new(x, y, w, h);
        match self {
            Snap::Maximized => area,
            Snap::Left => g(l, (area.y, area.h)),
            Snap::Right => g(r, (area.y, area.h)),
            Snap::TopLeft => g(l, t),
            Snap::TopRight => g(r, t),
            Snap::BottomLeft => g(l, b),
            Snap::BottomRight => g(r, b),
            // Vùng nhỏ lại (thanh bar hiện, đổi màn hình): phần còn trong vùng.
            Snap::Rect(geo) => geo.intersect(&area).unwrap_or_else(|| clamp(geo, area)),
        }
    }

    /// Ô muốn xếp vào khi đang kéo cửa sổ và con trỏ ở `(x, y)`: chạm mép trái/phải là nửa màn
    /// hình (gần góc trên/dưới thì một phần tư), chạm mép trên (kể cả vùng thanh bar) là phóng to.
    pub fn at_edge(x: f64, y: f64, area: Geo) -> Option<Snap> {
        const EDGE: f64 = 4.0;
        const CORNER: f64 = 64.0;
        let (x0, y0) = (area.x as f64, area.y as f64);
        let (x1, y1) = (area.right() as f64, area.bottom() as f64);
        // Chỉ tính đúng dải sát mép: con trỏ đi tiếp sang màn hình bên cạnh thì không xếp.
        let left = x >= x0 - EDGE && x < x0 + EDGE;
        let right = x >= x1 - 1.0 - EDGE && x < x1 + EDGE;
        let top = y < y0 + EDGE;
        let near_top = y < y0 + CORNER;
        let near_bottom = y >= y1 - CORNER;
        match (left, right) {
            (true, _) if near_top => Some(Snap::TopLeft),
            (true, _) if near_bottom => Some(Snap::BottomLeft),
            (true, _) => Some(Snap::Left),
            (_, true) if near_top => Some(Snap::TopRight),
            (_, true) if near_bottom => Some(Snap::BottomRight),
            (_, true) => Some(Snap::Right),
            _ if top => Some(Snap::Maximized),
            _ => None,
        }
    }

    /// Phím mũi tên (giữ phím chính + Shift): ghép như KDE. Đang nửa trái bấm lên thành góc trên
    /// trái, bấm sang phải thì thôi xếp, bấm xuống khi đang phóng to thì thu về…
    pub fn step(current: Option<Snap>, dir: Direction) -> Option<Snap> {
        use Snap::*;
        // Đang ở khung chia đôi (`Rect`): như chưa xếp.
        match (dir, current) {
            (Direction::Left, None | Some(Rect(_) | Maximized | Left | TopLeft | BottomLeft)) => Some(Left),
            (Direction::Left, Some(Right)) => None,
            (Direction::Left, Some(TopRight)) => Some(TopLeft),
            (Direction::Left, Some(BottomRight)) => Some(BottomLeft),
            (Direction::Right, None | Some(Rect(_) | Maximized | Right | TopRight | BottomRight)) => Some(Right),
            (Direction::Right, Some(Left)) => None,
            (Direction::Right, Some(TopLeft)) => Some(TopRight),
            (Direction::Right, Some(BottomLeft)) => Some(BottomRight),
            (Direction::Up, None | Some(Rect(_) | Maximized)) => Some(Maximized),
            (Direction::Up, Some(Left | TopLeft)) => Some(TopLeft),
            (Direction::Up, Some(Right | TopRight)) => Some(TopRight),
            (Direction::Up, Some(BottomLeft)) => Some(Left),
            (Direction::Up, Some(BottomRight)) => Some(Right),
            (Direction::Down, None | Some(Rect(_) | Maximized)) => None,
            (Direction::Down, Some(Left | BottomLeft)) => Some(BottomLeft),
            (Direction::Down, Some(Right | BottomRight)) => Some(BottomRight),
            (Direction::Down, Some(TopLeft)) => Some(Left),
            (Direction::Down, Some(TopRight)) => Some(Right),
        }
    }
}

/// Chỗ thả khi giữ Shift kéo cửa sổ (xem [`Floating::split_target`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitDrop {
    /// Cửa sổ dưới con trỏ: sang `theirs`. `None`: con trỏ ở chỗ trống, chỉ cửa sổ đang kéo xếp vào.
    pub target: Option<WinId>,
    /// Ô của cửa sổ đang kéo sau khi thả (cũng là khung xem trước).
    pub mine: Snap,
    pub theirs: Snap,
}

/// Mỗi nửa phải rộng / cao ít nhất chừng này mới chia.
const MIN_HALF: i32 = 160;

/// Mép được giữ cố định khi app đổi cỡ (đang kéo mép đối diện).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Anchor {
    /// Giữ mép phải (đang kéo mép trái).
    pub right: bool,
    /// Giữ mép dưới (đang kéo mép trên).
    pub bottom: bool,
}

/// Một cửa sổ đang hiện: vị trí, và cỡ cần báo cho app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub id: WinId,
    pub geo: Geo,
}

/// Cửa sổ phải chừa lại trong vùng chừng này pixel theo chiều ngang, và mép trên không được
/// cao hơn vùng hay thấp quá đáy vùng chừng này, để luôn nắm kéo lại được.
const KEEP_X: i32 = 64;
const KEEP_Y: i32 = 48;
/// Sau khi kéo đổi cỡ xong, chờ tối đa chừng này lần app vẽ để app theo kịp cỡ cuối.
const SETTLE_COMMITS: u8 = 4;

#[derive(Clone, Debug)]
struct Entry {
    id: WinId,
    /// Vị trí và cỡ thật (theo lần vẽ gần nhất). `None`: app mới mở, chưa vẽ lần nào.
    geo: Option<Geo>,
    /// Cỡ đang xin app (lúc đổi cỡ, xếp ô, vừa chuyển sang). `None`: để nguyên cỡ app đang có.
    request: Option<(i32, i32)>,
    anchor: Anchor,
    resizing: bool,
    /// Số lần vẽ còn chờ trước khi bỏ `request` và `anchor` (sau khi đổi cỡ xong).
    settle: u8,
    /// Ô đang xếp vào (phóng to, nửa, một phần tư).
    snap: Option<Snap>,
    /// Vị trí và cỡ trước khi xếp vào ô.
    restore: Option<Geo>,
    minimized: bool,
}

impl Entry {
    fn new(id: WinId) -> Self {
        Self {
            id,
            geo: None,
            request: None,
            anchor: Anchor::default(),
            resizing: false,
            settle: 0,
            snap: None,
            restore: None,
            minimized: false,
        }
    }

    /// Cỡ cửa sổ sắp có: cỡ đang xin app, không thì cỡ thật.
    fn size(&self, geo: Geo) -> (i32, i32) {
        self.request.unwrap_or((geo.w, geo.h))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Floating {
    /// Theo thứ tự thêm vào: thứ tự tab trên thanh bar.
    entries: Vec<Entry>,
    /// Thứ tự chồng, dưới cùng trước.
    stack: Vec<WinId>,
    /// Chỗ cũ của cửa sổ đã chuyển sang desktop khác, để lúc quay lại đặt đúng chỗ đó.
    remembered: HashMap<WinId, Geo>,
}

impl Floating {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, id: WinId) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }

    /// Mọi cửa sổ theo thứ tự thêm vào (thứ tự tab).
    pub fn list(&self) -> Vec<WinId> {
        self.entries.iter().map(|e| e.id).collect()
    }

    fn entry(&self, id: WinId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn entry_mut(&mut self, id: WinId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    /// Cửa sổ mới mở ngay trên desktop này: app tự chọn cỡ, đặt chỗ khi app vẽ lần đầu.
    pub fn add_new(&mut self, id: WinId) {
        if self.contains(id) {
            return;
        }
        self.entries.push(Entry::new(id));
        self.stack.push(id);
    }

    /// Cửa sổ mới mở phóng to sẵn (app X11 mở đúng cỡ màn hình, xem compositor `wayland::xdg_shell`):
    /// phủ cả vùng ngay từ lần vẽ đầu; bỏ phóng to thì về một cỡ vừa phải ở chỗ trống.
    pub fn add_new_maximized(&mut self, id: WinId, area: Geo) {
        if self.contains(id) {
            return;
        }
        self.add_moved(id, area);
        self.set_maximized(id, true, area);
    }

    /// Cửa sổ chuyển từ desktop khác sang: về chỗ cũ nếu từng ở đây, không thì một cỡ vừa phải
    /// đặt vào chỗ trống (cửa sổ đang toàn màn hình hay đang là một ô thì cỡ cũ không còn hợp).
    pub fn add_moved(&mut self, id: WinId, area: Geo) {
        if self.contains(id) {
            return;
        }
        let geo = match self.remembered.remove(&id) {
            Some(g) => clamp(g, area),
            None => {
                let w = ((area.w as f32 * 0.6) as i32).clamp(480.min(area.w), area.w);
                let h = ((area.h as f32 * 0.7) as i32).clamp(360.min(area.h), area.h);
                self.place(w, h, area, id)
            }
        };
        let mut e = Entry::new(id);
        e.geo = Some(geo);
        e.request = Some((geo.w, geo.h));
        e.settle = SETTLE_COMMITS;
        self.entries.push(e);
        self.stack.push(id);
    }

    /// Bỏ cửa sổ khỏi desktop này (đóng, hoặc chuyển sang desktop khác: nhớ chỗ của nó).
    pub fn remove(&mut self, id: WinId) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else { return false };
        let e = self.entries.remove(pos);
        self.stack.retain(|&s| s != id);
        let current = e.geo.map(|g| {
            let (w, h) = e.size(g);
            Geo::new(g.x, g.y, w, h)
        });
        if let Some(g) = e.restore.or(current) {
            self.remembered.insert(id, g);
        }
        true
    }

    /// Quên chỗ đã nhớ (cửa sổ đã đóng hẳn).
    pub fn forget(&mut self, id: WinId) {
        self.remembered.remove(&id);
    }

    /// Cửa sổ đang chọn: cửa sổ trên cùng chưa thu nhỏ.
    pub fn focused(&self) -> Option<WinId> {
        self.stack.iter().rev().copied().find(|&id| self.entry(id).is_some_and(|e| !e.minimized))
    }

    /// Đưa lên trên cùng và chọn (hiện lại nếu đang thu nhỏ).
    pub fn raise(&mut self, id: WinId) -> bool {
        let Some(e) = self.entry_mut(id) else { return false };
        e.minimized = false;
        self.stack.retain(|&s| s != id);
        self.stack.push(id);
        true
    }

    /// Chọn cửa sổ trước/sau theo thứ tự tab và đưa lên trên cùng.
    pub fn cycle(&mut self, step: i32) {
        let ids = self.list();
        if ids.is_empty() {
            return;
        }
        let n = ids.len() as i32;
        let next = match self.focused().and_then(|f| ids.iter().position(|&i| i == f)) {
            Some(i) => ids[(i as i32 + step).rem_euclid(n) as usize],
            None => ids[0],
        };
        self.raise(next);
    }

    pub fn minimize(&mut self, id: WinId) {
        if let Some(e) = self.entry_mut(id) {
            e.minimized = true;
        }
    }

    pub fn is_minimized(&self, id: WinId) -> bool {
        self.entry(id).is_some_and(|e| e.minimized)
    }

    /// Ô đang xếp vào, nếu có.
    pub fn snap(&self, id: WinId) -> Option<Snap> {
        self.entry(id).and_then(|e| e.snap)
    }

    pub fn is_maximized(&self, id: WinId) -> bool {
        self.snap(id) == Some(Snap::Maximized)
    }

    /// Phóng to cho kín vùng, hoặc thôi (về chỗ và cỡ trước khi xếp).
    pub fn set_maximized(&mut self, id: WinId, on: bool, area: Geo) {
        self.set_snap(id, on.then_some(Snap::Maximized), area);
    }

    /// Xếp cửa sổ vào ô `tile`, hoặc thôi xếp (`None`: về chỗ và cỡ trước khi xếp). Chuyển từ ô
    /// này sang ô khác vẫn nhớ chỗ trước khi xếp lần đầu.
    pub fn set_snap(&mut self, id: WinId, snap: Option<Snap>, area: Geo) {
        let Some(e) = self.entry_mut(id) else { return };
        let Some(geo) = e.geo else { return };
        match snap {
            Some(t) => {
                if e.snap.is_none() {
                    // Cỡ sắp có (app có thể chưa kịp vẽ cỡ vừa xin), không phải cỡ cũ.
                    let (w, h) = e.size(geo);
                    e.restore = Some(Geo::new(geo.x, geo.y, w, h));
                }
                let r = t.rect(area);
                e.snap = Some(t);
                e.geo = Some(Geo::new(r.x, r.y, geo.w, geo.h));
                e.request = Some((r.w, r.h));
                e.anchor = Anchor::default();
            }
            None => {
                e.snap = None;
                if let Some(prev) = e.restore.take() {
                    e.geo = Some(Geo::new(prev.x, prev.y, geo.w, geo.h));
                    e.request = Some((prev.w, prev.h));
                    e.settle = SETTLE_COMMITS;
                }
            }
        }
    }

    /// Thôi xếp nhưng giữ nguyên chỗ và cỡ hiện tại (bắt đầu kéo mép một cửa sổ đang nửa màn hình).
    pub fn unsnap_in_place(&mut self, id: WinId) {
        if let Some(e) = self.entry_mut(id) {
            e.snap = None;
            e.restore = None;
        }
    }

    /// Chỗ thả khi đang kéo cửa sổ `id` với Shift tới điểm (`x`, `y`), như kéo vào ô của KDE: chia
    /// đôi màn hình theo cạnh dài hơn (ngang thì trái / phải), cửa sổ đang kéo vào nửa có con trỏ,
    /// cửa sổ trên cùng dưới con trỏ (nếu có) sang nửa kia. Cửa sổ dưới con trỏ đang xếp vào một ô
    /// (nửa màn hình…) thì chia đôi ô đó thay cho cả màn hình: hai cửa sổ nửa trái / phải, thả cái
    /// thứ ba lên nửa phải là thành hai góc phải. `None`: chỗ chia nhỏ quá ([`MIN_HALF`]).
    pub fn split_target(&self, id: WinId, x: f64, y: f64, area: Geo) -> Option<SplitDrop> {
        let (px, py) = (x.floor() as i32, y.floor() as i32);
        let target = self.stack.iter().rev().copied().filter(|&w| w != id).find(|&w| {
            self.entry(w).filter(|e| !e.minimized).and_then(|e| e.geo.map(|g| (e, g))).is_some_and(|(e, g)| {
                let (w, h) = e.size(g);
                Geo::new(g.x, g.y, w, h).contains(px, py)
            })
        });
        let place = target.and_then(|w| self.snap(w)).map_or(area, |s| s.rect(area));
        let across = place.w >= place.h;
        let (first, second) = if across {
            let hw = place.w / 2;
            (Geo::new(place.x, place.y, hw, place.h), Geo::new(place.x + hw, place.y, place.w - hw, place.h))
        } else {
            let hh = place.h / 2;
            (Geo::new(place.x, place.y, place.w, hh), Geo::new(place.x, place.y + hh, place.w, place.h - hh))
        };
        if first.w.min(first.h) < MIN_HALF {
            return None;
        }
        let in_second = if across { px >= second.x } else { py >= second.y };
        let (mine, theirs) = if in_second { (second, first) } else { (first, second) };
        Some(SplitDrop { target, mine: Snap::of_rect(mine, area), theirs: Snap::of_rect(theirs, area) })
    }

    /// Thả chia đôi (xem [`Floating::split_target`]): cửa sổ dưới con trỏ sang nửa kia, cửa sổ `id`
    /// vào nửa này và lên trên cùng. Cả hai nhớ chỗ và cỡ trước đó như khi xếp nửa màn hình.
    pub fn apply_split(&mut self, id: WinId, drop: SplitDrop, area: Geo) {
        if let Some(target) = drop.target {
            self.set_snap(target, Some(drop.theirs), area);
        }
        self.set_snap(id, Some(drop.mine), area);
        self.raise(id);
    }

    /// Vị trí và cỡ thật hiện tại.
    pub fn geo(&self, id: WinId) -> Option<Geo> {
        self.entry(id).and_then(|e| e.geo)
    }

    /// Kéo cửa sổ: đặt góc trên trái về (x, y), giữ trong vùng.
    pub fn move_to(&mut self, id: WinId, x: i32, y: i32, area: Geo) {
        let Some(e) = self.entry_mut(id) else { return };
        let Some(geo) = e.geo else { return };
        let (w, h) = e.size(geo);
        let g = clamp(Geo::new(x, y, w, h), area);
        e.geo = Some(Geo::new(g.x, g.y, geo.w, geo.h));
        e.anchor = Anchor::default();
    }

    /// Mép dính: nếu đặt cửa sổ ở (x, y) làm một mép của nó nằm trong vòng `dist` pixel quanh mép
    /// vùng hoặc mép một cửa sổ khác đang hiện (cạnh nhau hay thẳng hàng), trả về vị trí đã dính.
    pub fn magnet(&self, id: WinId, x: i32, y: i32, area: Geo, dist: i32) -> (i32, i32) {
        let Some(e) = self.entry(id) else { return (x, y) };
        let Some(geo) = e.geo else { return (x, y) };
        let (w, h) = e.size(geo);
        let others: Vec<Geo> = self.shown_geos(id);
        // Khoảng dời nhỏ nhất (theo trị tuyệt đối) đưa một mép tới đích, nếu trong vòng `dist`.
        let best = |pairs: &mut dyn Iterator<Item = (i32, i32)>| -> Option<i32> {
            pairs.map(|(edge, target)| target - edge).filter(|d| d.abs() <= dist).min_by_key(|d| d.abs())
        };
        let near_v = |o: &Geo| y < o.bottom() + dist && y + h > o.y - dist;
        let near_h = |o: &Geo| x < o.right() + dist && x + w > o.x - dist;
        let mut xs: Vec<(i32, i32)> = vec![(x, area.x), (x + w, area.right())];
        let mut ys: Vec<(i32, i32)> = vec![(y, area.y), (y + h, area.bottom())];
        for o in &others {
            if near_v(o) {
                xs.extend([(x, o.right()), (x + w, o.x), (x, o.x), (x + w, o.right())]);
            }
            if near_h(o) {
                ys.extend([(y, o.bottom()), (y + h, o.y), (y, o.y), (y + h, o.bottom())]);
            }
        }
        let dx = best(&mut xs.into_iter()).unwrap_or(0);
        let dy = best(&mut ys.into_iter()).unwrap_or(0);
        (x + dx, y + dy)
    }

    /// Đang kéo mép: xin app cỡ `w×h`, giữ cố định các mép theo `anchor`.
    pub fn request_size(&mut self, id: WinId, w: i32, h: i32, anchor: Anchor) {
        if let Some(e) = self.entry_mut(id) {
            e.request = Some((w.max(1), h.max(1)));
            e.anchor = anchor;
            e.resizing = true;
        }
    }

    /// Thả chuột sau khi kéo mép: giữ cỡ cuối và các mép cố định thêm vài lần vẽ cho app theo kịp.
    pub fn end_resize(&mut self, id: WinId) {
        if let Some(e) = self.entry_mut(id) {
            e.resizing = false;
            e.settle = SETTLE_COMMITS;
        }
    }

    /// App vừa vẽ xong với cỡ thật `w×h`. Lần đầu thì đặt cửa sổ vào chỗ trống; các lần sau giữ
    /// cố định mép đang neo. Trả về `true` nếu vị trí hoặc cỡ đổi.
    ///
    /// Lần đầu mà cửa sổ to hơn vùng (app lấy cỡ màn hình làm cỡ mặc định, như GridCraft, nên phần
    /// dưới lọt khỏi màn hình vì thanh bar): to bằng cả vùng thì phóng to, to hơn một chiều thì xin
    /// app thu lại cho vừa vùng, như KWin.
    pub fn committed(&mut self, id: WinId, w: i32, h: i32, area: Geo) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else { return false };
        let Some(old) = self.entries[pos].geo else {
            if w >= area.w && h >= area.h {
                let r = Snap::Maximized.rect(area);
                let restore = self.place(((area.w as f32 * 0.6) as i32).max(1), ((area.h as f32 * 0.7) as i32).max(1), area, id);
                let e = &mut self.entries[pos];
                e.geo = Some(Geo::new(r.x, r.y, w, h));
                e.snap = Some(Snap::Maximized);
                e.restore = Some(restore);
                e.request = Some((r.w, r.h));
                return true;
            }
            let fit = (w.min(area.w), h.min(area.h));
            let geo = self.place(fit.0, fit.1, area, id);
            let e = &mut self.entries[pos];
            e.geo = Some(Geo::new(geo.x, geo.y, w, h));
            if fit != (w, h) {
                e.request = Some(fit);
                e.settle = SETTLE_COMMITS;
            }
            return true;
        };
        let e = &mut self.entries[pos];
        let (x, y) = match e.snap {
            Some(t) => {
                let r = t.rect(area);
                (r.x, r.y)
            }
            None => (
                if e.anchor.right { old.right() - w } else { old.x },
                if e.anchor.bottom { old.bottom() - h } else { old.y },
            ),
        };
        let geo = Geo::new(x, y, w, h);
        e.geo = Some(geo);
        if !e.resizing && e.snap.is_none() && e.request.is_some() {
            e.settle = e.settle.saturating_sub(1);
            if e.request == Some((w, h)) || e.settle == 0 {
                e.request = None;
                e.anchor = Anchor::default();
                e.settle = 0;
            }
        }
        geo != old
    }

    /// Các cửa sổ đang hiện, dưới cùng trước. Cỡ trong `geo` là cỡ cần báo cho app. Cửa sổ xếp ô
    /// luôn theo ô của vùng (kể cả khi vùng đổi), cửa sổ khác được kéo vào trong vùng nếu lọt ra.
    pub fn visible(&mut self, area: Geo) -> Vec<Placed> {
        let mut out = Vec::new();
        for &id in &self.stack {
            let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else { continue };
            let Some(geo) = e.geo else { continue };
            if e.minimized {
                continue;
            }
            let g = match e.snap {
                Some(t) => {
                    let r = t.rect(area);
                    e.request = Some((r.w, r.h));
                    e.geo = Some(Geo::new(r.x, r.y, geo.w, geo.h));
                    r
                }
                None => {
                    // Giữ trong vùng theo khung *sắp có* (app vẽ xong cỡ đang xin, mép neo đứng
                    // yên), rồi dời cả khung nếu cần. Vị trí trả về vẫn là chỗ của ảnh hiện tại,
                    // để mép neo không nhích trong lúc chờ app vẽ.
                    let (w, h) = e.size(geo);
                    let future = Geo::new(
                        if e.anchor.right { geo.right() - w } else { geo.x },
                        if e.anchor.bottom { geo.bottom() - h } else { geo.y },
                        w,
                        h,
                    );
                    let c = clamp(future, area);
                    let now = Geo::new(geo.x + c.x - future.x, geo.y + c.y - future.y, geo.w, geo.h);
                    e.geo = Some(now);
                    Geo::new(now.x, now.y, w, h)
                }
            };
            out.push(Placed { id, geo: g });
        }
        out
    }

    /// Chỗ và cỡ đang hiện của các cửa sổ khác (chưa thu nhỏ, đã vẽ).
    fn shown_geos(&self, except: WinId) -> Vec<Geo> {
        self.entries
            .iter()
            .filter(|e| e.id != except && !e.minimized)
            .filter_map(|e| e.geo.map(|g| (e, g)))
            .map(|(e, g)| {
                let (w, h) = e.size(g);
                Geo::new(g.x, g.y, w, h)
            })
            .collect()
    }

    /// Chọn chỗ cho cửa sổ cỡ `w×h`: chỗ ít đè lên các cửa sổ khác nhất; bằng nhau thì gần giữa
    /// vùng nhất. Thử các chỗ sát mép vùng, giữa vùng và sát mép từng cửa sổ khác.
    fn place(&self, w: i32, h: i32, area: Geo, id: WinId) -> Geo {
        let center = clamp(Geo::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h), area);
        let others = self.shown_geos(id);
        if others.is_empty() {
            return center;
        }
        let mut xs = vec![center.x, area.x, area.right() - w];
        let mut ys = vec![center.y, area.y, area.bottom() - h];
        for o in &others {
            xs.extend([o.x, o.right(), o.x - w, o.right() - w]);
            ys.extend([o.y, o.bottom(), o.y - h, o.bottom() - h]);
        }
        let mut best: Option<(i64, i64, Geo)> = None;
        for &x in &xs {
            for &y in &ys {
                let g = clamp(Geo::new(x, y, w, h), area);
                let overlap: i64 = others.iter().map(|o| g.overlap(o)).sum();
                let (dx, dy) = ((g.x - center.x) as i64, (g.y - center.y) as i64);
                let dist = dx * dx + dy * dy;
                if best.is_none_or(|(bo, bd, _)| (overlap, dist) < (bo, bd)) {
                    best = Some((overlap, dist, g));
                }
            }
        }
        best.map_or(center, |(_, _, g)| g)
    }
}

/// Giữ cửa sổ trong vùng đủ để nắm kéo lại: mép trên không cao hơn vùng, không thấp quá đáy, và
/// chừa ít nhất [`KEEP_X`] pixel theo chiều ngang. Cửa sổ vừa vùng thì giữ trọn trong vùng.
fn clamp(g: Geo, area: Geo) -> Geo {
    let mut g = g;
    if g.w <= area.w {
        g.x = g.x.clamp(area.x.min(area.right() - g.w), (area.right() - g.w).max(area.x));
    } else {
        g.x = g.x.clamp(area.x + KEEP_X - g.w, area.right() - KEEP_X);
    }
    if g.h <= area.h {
        g.y = g.y.clamp(area.y, (area.bottom() - g.h).max(area.y));
    } else {
        g.y = g.y.clamp(area.y, area.bottom() - KEEP_Y);
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Geo = Geo::new(0, 34, 1600, 866);

    fn placed(f: &mut Floating) -> Vec<(WinId, Geo)> {
        f.visible(AREA).into_iter().map(|p| (p.id, p.geo)).collect()
    }

    fn open(f: &mut Floating, id: WinId, w: i32, h: i32) {
        f.add_new(id);
        f.committed(id, w, h, AREA);
    }

    #[test]
    fn new_window_waits_for_first_commit_then_centers() {
        let mut f = Floating::new();
        f.add_new(1);
        assert!(placed(&mut f).is_empty(), "chưa vẽ thì chưa hiện");
        assert_eq!(f.focused(), Some(1));
        assert!(f.committed(1, 800, 600, AREA));
        assert_eq!(placed(&mut f), vec![(1, Geo::new(400, 167, 800, 600))]);
    }

    #[test]
    fn new_window_bigger_than_the_area_is_fitted() {
        // Cỡ màn hình (có cả chỗ của thanh bar): phóng to.
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, AREA.w, AREA.h + 34, AREA);
        assert!(f.is_maximized(1));
        assert_eq!(placed(&mut f), vec![(1, AREA)]);
        f.set_maximized(1, false, AREA);
        let g = placed(&mut f)[0].1;
        assert!(g.w < AREA.w && g.h < AREA.h, "bỏ phóng to: cỡ vừa phải {g:?}");
        // Cao hơn vùng nhưng hẹp: xin app thu lại cho vừa chiều cao, không phóng to.
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, 900, AREA.h + 100, AREA);
        assert!(!f.is_maximized(1));
        let g = placed(&mut f)[0].1;
        assert_eq!((g.w, g.h), (900, AREA.h));
        assert!(g.y >= AREA.y && g.bottom() <= AREA.bottom(), "{g:?}");
        // Vừa vùng: giữ nguyên cỡ app chọn.
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, 800, 600, AREA);
        assert_eq!(placed(&mut f)[0].1, Geo::new(400, 167, 800, 600));
    }

    #[test]
    fn new_window_can_open_maximized() {
        let mut f = Floating::new();
        f.add_new_maximized(1, AREA);
        assert!(f.is_maximized(1));
        assert_eq!(placed(&mut f), vec![(1, AREA)], "phủ cả vùng, xin app đúng cỡ vùng");
        f.committed(1, AREA.w, AREA.h, AREA);
        assert_eq!(f.geo(1), Some(AREA), "app vẽ đúng cỡ đã xin");
        f.set_maximized(1, false, AREA);
        let g = placed(&mut f)[0].1;
        assert!(g.w < AREA.w && g.h < AREA.h, "bỏ phóng to: cỡ vừa phải {g:?}");
    }

    #[test]
    fn smart_placement_avoids_overlap() {
        let mut f = Floating::new();
        open(&mut f, 1, 500, 400);
        open(&mut f, 2, 500, 400);
        let (a, b) = (f.geo(1).unwrap(), f.geo(2).unwrap());
        assert_eq!(a.overlap(&b), 0, "còn đủ chỗ thì không đè: {a:?} {b:?}");
        // Màn hình đã kín: chọn chỗ đè ít nhất, không chồng khít lên một cửa sổ có sẵn.
        open(&mut f, 3, 900, 700);
        let c = f.geo(3).unwrap();
        let full = 900 * 700;
        // Cửa sổ thứ hai 700×500 cạnh một cửa sổ giữa màn hình: không có chỗ trống nào đủ, nên chọn
        // chỗ đè ít nhất (250 × 317).
        let mut g = Floating::new();
        open(&mut g, 1, 700, 500);
        open(&mut g, 2, 700, 500);
        assert_eq!(g.geo(1).unwrap().overlap(&g.geo(2).unwrap()), 250 * 317);
        assert!(c.overlap(&a) < full && c.overlap(&b) < full, "{c:?}");
        for g in [a, b, c] {
            assert!(g.x >= AREA.x && g.right() <= AREA.right() && g.y >= AREA.y && g.bottom() <= AREA.bottom());
        }
    }

    #[test]
    fn raise_minimize_and_cycle() {
        let mut f = Floating::new();
        for id in 1..=3 {
            open(&mut f, id, 400, 300);
        }
        assert_eq!(f.focused(), Some(3));
        f.raise(1);
        assert_eq!(placed(&mut f).iter().map(|p| p.0).collect::<Vec<_>>(), vec![2, 3, 1]);
        f.minimize(1);
        assert_eq!(f.focused(), Some(3));
        assert!(!placed(&mut f).iter().any(|p| p.0 == 1));
        // Bấm tab của cửa sổ đã thu nhỏ: hiện lại và lên trên cùng.
        f.raise(1);
        assert_eq!(f.focused(), Some(1));
        f.cycle(1); // theo thứ tự tab: 1 → 2
        assert_eq!(f.focused(), Some(2));
        f.cycle(-1);
        f.cycle(-1); // 2 → 1 → 3
        assert_eq!(f.focused(), Some(3));
        assert_eq!(f.list(), vec![1, 2, 3]);
    }

    #[test]
    fn move_keeps_window_reachable() {
        let mut f = Floating::new();
        open(&mut f, 1, 800, 600);
        f.move_to(1, 100, 200, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(100, 200, 800, 600)));
        // Kéo lên quá thanh bar, ra ngoài mép phải: bị giữ lại trong vùng.
        f.move_to(1, 5000, -300, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(800, 34, 800, 600)));
        // Cửa sổ to hơn vùng: được lọt một phần ra ngoài nhưng vẫn chừa chỗ nắm.
        f.committed(1, 2000, 1200, AREA);
        f.move_to(1, -5000, 5000, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(64 - 2000, 900 - 48, 2000, 1200)));
    }

    #[test]
    fn magnet_sticks_to_area_and_neighbours() {
        let mut f = Floating::new();
        open(&mut f, 1, 600, 400);
        f.move_to(1, 100, 100, AREA);
        open(&mut f, 2, 500, 300);
        // Gần mép trái vùng (7 px): dính vào mép.
        assert_eq!(f.magnet(2, 7, 300, AREA, 10), (0, 300));
        // Mép trái gần mép phải cửa sổ 1 (ở x = 700), cùng tầm cao: dính sát cạnh.
        assert_eq!(f.magnet(2, 706, 150, AREA, 10), (700, 150));
        // Đặt sát cạnh cửa sổ 1: mép trên cũng thẳng hàng với mép trên của nó.
        assert_eq!(f.magnet(2, 705, 104, AREA, 10), (700, 100));
        // Xa quá thì không dính.
        assert_eq!(f.magnet(2, 760, 300, AREA, 10), (760, 300));
        // Ở tận dưới, không cùng tầm cao với cửa sổ 1: mép phải cửa sổ 1 không hút.
        assert_eq!(f.magnet(2, 705, 560, AREA, 10).0, 705);
    }

    #[test]
    fn resize_from_left_keeps_right_edge() {
        let mut f = Floating::new();
        open(&mut f, 1, 800, 600);
        f.move_to(1, 400, 200, AREA);
        f.request_size(1, 900, 600, Anchor { right: true, bottom: false });
        // App chưa vẽ cỡ mới: báo cỡ mới, vị trí vẫn như cũ.
        assert_eq!(placed(&mut f), vec![(1, Geo::new(400, 200, 900, 600))]);
        // App vẽ xong 900 px: mép phải giữ nguyên ở 1200.
        assert!(f.committed(1, 900, 600, AREA));
        assert_eq!(f.geo(1), Some(Geo::new(300, 200, 900, 600)));
        f.end_resize(1);
        // Lần vẽ cuối khớp cỡ đã xin: bỏ neo, từ đây app tự đổi cỡ thì mép trái đứng yên.
        f.committed(1, 900, 600, AREA);
        f.committed(1, 950, 600, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(300, 200, 950, 600)));
        assert_eq!(placed(&mut f), vec![(1, Geo::new(300, 200, 950, 600))]);
    }

    #[test]
    fn resize_from_left_at_right_screen_edge_keeps_right_edge() {
        // Cửa sổ sát mép phải màn hình, kéo mép trái sang trái: cỡ mới với vị trí cũ thì tràn ra
        // ngoài, nhưng không được vì thế mà dời cửa sổ (mép phải phải đứng yên ở 1600).
        let mut f = Floating::new();
        open(&mut f, 1, 698, 500);
        f.move_to(1, 902, 46, AREA);
        assert_eq!(f.geo(1).unwrap().right(), 1600);
        for w in [800, 900, 997] {
            f.request_size(1, w, 500, Anchor { right: true, bottom: false });
            let p = f.visible(AREA)[0].geo;
            assert_eq!(p.x + f.geo(1).unwrap().w, 1600, "trong lúc chờ app vẽ {w}");
            f.committed(1, w, 500, AREA);
            assert_eq!(f.geo(1).unwrap().right(), 1600, "sau khi app vẽ {w}");
        }
        f.end_resize(1);
        f.committed(1, 997, 500, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(603, 46, 997, 500)));
    }

    #[test]
    fn maximize_fills_area_and_restores() {
        let mut f = Floating::new();
        open(&mut f, 1, 800, 600);
        f.move_to(1, 100, 100, AREA);
        f.set_maximized(1, true, AREA);
        assert!(f.is_maximized(1));
        assert_eq!(placed(&mut f), vec![(1, AREA)]);
        f.committed(1, AREA.w, AREA.h, AREA);
        // Vùng đổi (ví dụ đổi tỉ lệ màn hình): cửa sổ phóng to theo vùng mới.
        let smaller = Geo::new(0, 34, 1200, 600);
        assert_eq!(f.visible(smaller)[0].geo, smaller);
        f.set_maximized(1, false, AREA);
        assert_eq!(placed(&mut f), vec![(1, Geo::new(100, 100, 800, 600))]);
        f.committed(1, 800, 600, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(100, 100, 800, 600)));
    }

    #[test]
    fn snaps_cover_the_area() {
        assert_eq!(Snap::Left.rect(AREA), Geo::new(0, 34, 800, 866));
        assert_eq!(Snap::Right.rect(AREA), Geo::new(800, 34, 800, 866));
        assert_eq!(Snap::TopRight.rect(AREA), Geo::new(800, 34, 800, 433));
        assert_eq!(Snap::BottomLeft.rect(AREA), Geo::new(0, 467, 800, 433));
        // Vùng lẻ: hai nửa vẫn khít, không hụt pixel nào.
        let odd = Geo::new(0, 0, 1001, 701);
        assert_eq!(Snap::Left.rect(odd).w + Snap::Right.rect(odd).w, 1001);
        assert_eq!(Snap::TopLeft.rect(odd).h + Snap::BottomLeft.rect(odd).h, 701);
    }

    #[test]
    fn edge_zones_while_dragging() {
        assert_eq!(Snap::at_edge(1.0, 400.0, AREA), Some(Snap::Left));
        assert_eq!(Snap::at_edge(1599.0, 400.0, AREA), Some(Snap::Right));
        assert_eq!(Snap::at_edge(0.0, 50.0, AREA), Some(Snap::TopLeft));
        assert_eq!(Snap::at_edge(1599.0, 880.0, AREA), Some(Snap::BottomRight));
        // Mép trên, kể cả khi con trỏ lên tới thanh bar.
        assert_eq!(Snap::at_edge(800.0, 10.0, AREA), Some(Snap::Maximized));
        assert_eq!(Snap::at_edge(800.0, 400.0, AREA), None);
        // Đi tiếp sang màn hình bên phải: không xếp.
        assert_eq!(Snap::at_edge(1700.0, 400.0, AREA), None);
    }

    #[test]
    fn keyboard_steps_like_kde() {
        use Direction::*;
        assert_eq!(Snap::step(None, Left), Some(Snap::Left));
        assert_eq!(Snap::step(Some(Snap::Left), Up), Some(Snap::TopLeft));
        assert_eq!(Snap::step(Some(Snap::TopLeft), Right), Some(Snap::TopRight));
        assert_eq!(Snap::step(Some(Snap::TopRight), Down), Some(Snap::Right));
        assert_eq!(Snap::step(Some(Snap::Right), Left), None);
        assert_eq!(Snap::step(None, Up), Some(Snap::Maximized));
        assert_eq!(Snap::step(Some(Snap::Maximized), Down), None);
    }

    #[test]
    fn snap_then_unsnap_restores_and_remembers() {
        let mut f = Floating::new();
        open(&mut f, 1, 700, 500);
        f.move_to(1, 120, 140, AREA);
        f.set_snap(1, Some(Snap::Left), AREA);
        assert_eq!(placed(&mut f), vec![(1, Snap::Left.rect(AREA))]);
        f.committed(1, 800, 866, AREA);
        // Từ nửa trái sang phóng to rồi thôi: về chỗ trước lần xếp đầu tiên.
        f.set_snap(1, Some(Snap::Maximized), AREA);
        f.set_snap(1, None, AREA);
        assert_eq!(placed(&mut f), vec![(1, Geo::new(120, 140, 700, 500))]);
        // Chuyển desktop khi đang xếp: quay lại thì về chỗ trước khi xếp.
        f.set_snap(1, Some(Snap::Right), AREA);
        f.remove(1);
        f.add_moved(1, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(120, 140, 700, 500)));
        // Kéo mép một cửa sổ đang nửa màn hình: thôi xếp, giữ nguyên chỗ.
        f.set_snap(1, Some(Snap::Left), AREA);
        f.committed(1, 800, 866, AREA);
        f.unsnap_in_place(1);
        assert_eq!(f.snap(1), None);
        assert_eq!(f.geo(1), Some(Geo::new(0, 34, 800, 866)));
    }

    #[test]
    fn moving_away_and_back_restores_place() {
        let mut f = Floating::new();
        open(&mut f, 1, 700, 500);
        f.move_to(1, 50, 60, AREA);
        assert!(f.remove(1));
        assert!(f.is_empty());
        f.add_moved(1, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(50, 60, 700, 500)));
        // Cửa sổ chưa từng ở đây: cỡ 60% × 70% vùng, đặt vào chỗ ít đè nhất.
        f.add_moved(2, AREA);
        let g = f.geo(2).unwrap();
        assert_eq!((g.w, g.h), (960, 606));
        assert!(g.overlap(&Geo::new(50, 60, 700, 500)) < 700 * 500);
    }

    /// Hai cửa sổ: 1 to bên trái (dưới), 2 nhỏ bên phải (trên cùng). Trả về vùng.
    fn two(f: &mut Floating) -> Geo {
        let area = Geo::new(0, 0, 1600, 1000);
        f.add_new(1);
        f.committed(1, 1000, 800, area);
        f.move_to(1, 0, 0, area);
        f.add_new(2);
        f.committed(2, 400, 300, area);
        f.move_to(2, 1100, 600, area);
        area
    }

    #[test]
    fn shift_drop_splits_the_screen_not_the_window_under_the_pointer() {
        let mut f = Floating::new();
        let area = two(&mut f);
        // Cửa sổ 1 (0..1000) chỉ là bên được chia: nửa nào là theo màn hình (0..800 | 800..1600).
        let d = f.split_target(2, 700.0, 400.0, area).unwrap();
        assert_eq!(d, SplitDrop { target: Some(1), mine: Snap::Left, theirs: Snap::Right });
        let d = f.split_target(2, 900.0, 400.0, area).unwrap();
        assert_eq!(d, SplitDrop { target: Some(1), mine: Snap::Right, theirs: Snap::Left });
        // Gần mép trên vẫn là trái / phải (màn hình ngang).
        assert_eq!(f.split_target(2, 700.0, 50.0, area).unwrap().mine, Snap::Left);
        // Chỗ trống: chỉ cửa sổ đang kéo vào nửa màn hình.
        let d = f.split_target(2, 1300.0, 950.0, area).unwrap();
        assert_eq!((d.target, d.mine), (None, Snap::Right));
    }

    #[test]
    fn shift_drop_keeps_both_windows_floating_with_their_old_size() {
        let mut f = Floating::new();
        let area = two(&mut f);
        let d = f.split_target(2, 200.0, 400.0, area).unwrap();
        f.apply_split(2, d, area);
        let shown: Vec<(WinId, Geo)> = f.visible(area).into_iter().map(|p| (p.id, p.geo)).collect();
        assert_eq!(shown, vec![(1, Geo::new(800, 0, 800, 1000)), (2, Geo::new(0, 0, 800, 1000))], "2 trên cùng, nửa trái");
        assert_eq!(f.focused(), Some(2));
        // Vẫn là cửa sổ tự do: thôi xếp thì về cỡ cũ.
        f.set_snap(1, None, area);
        assert_eq!(f.visible(area).iter().find(|p| p.id == 1).map(|p| (p.geo.w, p.geo.h)), Some((1000, 800)));
        f.set_snap(2, None, area);
        assert_eq!(f.visible(area).iter().find(|p| p.id == 2).map(|p| (p.geo.w, p.geo.h)), Some((400, 300)));
    }

    #[test]
    fn shift_drop_on_a_half_splits_that_half() {
        let mut f = Floating::new();
        let area = two(&mut f);
        f.set_snap(1, Some(Snap::Left), area);
        f.set_snap(2, Some(Snap::Right), area);
        open(&mut f, 3, 500, 400);
        // Thả lên nửa phải (cửa sổ 2), phía dưới: 3 vào góc dưới phải, 2 lên góc trên phải, 1 để yên.
        let d = f.split_target(3, 1200.0, 700.0, area).unwrap();
        assert_eq!(d, SplitDrop { target: Some(2), mine: Snap::BottomRight, theirs: Snap::TopRight });
        f.apply_split(3, d, area);
        assert_eq!((f.snap(1), f.snap(2), f.snap(3)), (Some(Snap::Left), Some(Snap::TopRight), Some(Snap::BottomRight)));
        // Chia tiếp một góc (ngang): hai khung không có tên.
        open(&mut f, 4, 300, 300);
        let d = f.split_target(4, 1300.0, 100.0, area).unwrap();
        assert_eq!(d, SplitDrop { target: Some(2), mine: Snap::Rect(Geo::new(1200, 0, 400, 500)), theirs: Snap::Rect(Geo::new(800, 0, 400, 500)) });
    }

    #[test]
    fn tall_screens_split_top_and_bottom_and_tiny_places_not_at_all() {
        let mut f = Floating::new();
        let area = Geo::new(0, 0, 1000, 1600);
        open(&mut f, 1, 400, 300);
        let d = f.split_target(1, 500.0, 1200.0, area).unwrap();
        assert_eq!((d.target, d.mine), (None, Snap::Rect(Geo::new(0, 800, 1000, 800))));
        // Ô nhỏ quá: mỗi nửa dưới 160 px.
        open(&mut f, 2, 300, 300);
        f.set_snap(2, Some(Snap::Rect(Geo::new(0, 0, 300, 300))), area);
        assert_eq!(f.split_target(1, 100.0, 100.0, area), None);
    }

    #[test]
    fn a_split_rect_stays_inside_a_smaller_area() {
        let r = Snap::Rect(Geo::new(0, 0, 800, 1000)).rect(Geo::new(0, 40, 1600, 960));
        assert_eq!(r, Geo::new(0, 40, 800, 960));
    }
}
