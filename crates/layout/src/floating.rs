//! Desktop 3: cửa sổ tự do, đặt đâu cũng được, chồng lên nhau như KDE.
//!
//! [`Floating`] giữ vị trí, cỡ và thứ tự chồng của từng cửa sổ; compositor lo việc kéo thả và báo
//! cỡ cho app. Toạ độ là pixel logic nguyên, tính trên cả màn hình (giống vùng `area` truyền vào).
//!
//! App mới mở tự chọn cỡ của nó; lần đầu app vẽ xong ([`Floating::committed`]) mới đặt cửa sổ vào
//! giữa vùng. Lúc kéo mép trái hoặc mép trên để đổi cỡ, mép đối diện được giữ cố định cho tới khi
//! app vẽ xong cỡ mới, nên cửa sổ không bị giật.

use std::collections::HashMap;

use crate::WinId;

/// Hình chữ nhật pixel logic nguyên.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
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
}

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
/// Cửa sổ mới trùng chỗ cửa sổ khác thì lệch xuống phải chừng này.
const CASCADE: i32 = 32;
/// Sau khi kéo đổi cỡ xong, chờ tối đa chừng này lần app vẽ để app theo kịp cỡ cuối.
const SETTLE_COMMITS: u8 = 4;

#[derive(Clone, Debug)]
struct Entry {
    id: WinId,
    /// Vị trí và cỡ thật (theo lần vẽ gần nhất). `None`: app mới mở, chưa vẽ lần nào.
    geo: Option<Geo>,
    /// Cỡ đang xin app (lúc đổi cỡ, phóng to, vừa chuyển sang). `None`: để nguyên cỡ app đang có.
    request: Option<(i32, i32)>,
    anchor: Anchor,
    resizing: bool,
    /// Số lần vẽ còn chờ trước khi bỏ `request` và `anchor` (sau khi đổi cỡ xong).
    settle: u8,
    /// Vị trí và cỡ trước khi phóng to. `Some` nghĩa là đang phóng to.
    restore: Option<Geo>,
    minimized: bool,
}

impl Entry {
    /// Cỡ cửa sổ sắp có: cỡ đang xin app, không thì cỡ thật.
    fn size(&self, geo: Geo) -> (i32, i32) {
        self.request.unwrap_or((geo.w, geo.h))
    }

    fn new(id: WinId) -> Self {
        Self {
            id,
            geo: None,
            request: None,
            anchor: Anchor::default(),
            resizing: false,
            settle: 0,
            restore: None,
            minimized: false,
        }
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

    /// Cửa sổ chuyển từ desktop khác sang: về chỗ cũ nếu từng ở đây, không thì một cỡ vừa phải
    /// giữa vùng (cửa sổ đang toàn màn hình hay đang là một ô thì cỡ cũ không còn hợp).
    pub fn add_moved(&mut self, id: WinId, area: Geo) {
        if self.contains(id) {
            return;
        }
        let geo = match self.remembered.remove(&id) {
            Some(g) => clamp(g, area),
            None => {
                let w = ((area.w as f32 * 0.6) as i32).clamp(480.min(area.w), area.w);
                let h = ((area.h as f32 * 0.7) as i32).clamp(360.min(area.h), area.h);
                self.cascade(Geo::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h), area)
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
        if let Some(g) = e.restore.or(e.geo) {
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

    pub fn is_maximized(&self, id: WinId) -> bool {
        self.entry(id).is_some_and(|e| e.restore.is_some())
    }

    /// Phóng to cho kín vùng, hoặc trả về chỗ và cỡ trước đó.
    pub fn set_maximized(&mut self, id: WinId, on: bool, area: Geo) {
        let Some(e) = self.entry_mut(id) else { return };
        let Some(geo) = e.geo else { return };
        match (on, e.restore) {
            (true, None) => {
                e.restore = Some(geo);
                e.geo = Some(Geo::new(area.x, area.y, geo.w, geo.h));
                e.request = Some((area.w, area.h));
                e.anchor = Anchor::default();
            }
            (false, Some(prev)) => {
                e.restore = None;
                e.geo = Some(Geo::new(prev.x, prev.y, geo.w, geo.h));
                e.request = Some((prev.w, prev.h));
                e.settle = SETTLE_COMMITS;
            }
            _ => {}
        }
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

    /// App vừa vẽ xong với cỡ thật `w×h`. Lần đầu thì đặt cửa sổ vào giữa vùng; các lần sau giữ
    /// cố định mép đang neo. Trả về `true` nếu vị trí hoặc cỡ đổi.
    pub fn committed(&mut self, id: WinId, w: i32, h: i32, area: Geo) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else { return false };
        let Some(old) = self.entries[pos].geo else {
            let geo = self.cascade(Geo::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h), area);
            self.entries[pos].geo = Some(geo);
            return true;
        };
        let e = &mut self.entries[pos];
        let (x, y) = if e.restore.is_some() {
            (area.x, area.y)
        } else {
            (
                if e.anchor.right { old.right() - w } else { old.x },
                if e.anchor.bottom { old.bottom() - h } else { old.y },
            )
        };
        let geo = Geo::new(x, y, w, h);
        e.geo = Some(geo);
        if !e.resizing && e.restore.is_none() && e.request.is_some() {
            e.settle = e.settle.saturating_sub(1);
            if e.request == Some((w, h)) || e.settle == 0 {
                e.request = None;
                e.anchor = Anchor::default();
                e.settle = 0;
            }
        }
        geo != old
    }

    /// Các cửa sổ đang hiện, dưới cùng trước. Cỡ trong `geo` là cỡ cần báo cho app. Cửa sổ phóng to
    /// luôn kín vùng (kể cả khi vùng đổi), cửa sổ khác được kéo vào trong vùng nếu lọt ra ngoài.
    pub fn visible(&mut self, area: Geo) -> Vec<Placed> {
        let mut out = Vec::new();
        for &id in &self.stack {
            let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else { continue };
            let Some(geo) = e.geo else { continue };
            if e.minimized {
                continue;
            }
            let geo = if e.restore.is_some() {
                e.request = Some((area.w, area.h));
                e.geo = Some(Geo::new(area.x, area.y, geo.w, geo.h));
                area
            } else {
                let (w, h) = e.size(geo);
                let g = clamp(Geo::new(geo.x, geo.y, w, h), area);
                e.geo = Some(Geo::new(g.x, g.y, geo.w, geo.h));
                g
            };
            out.push(Placed { id, geo });
        }
        out
    }

    /// Lệch cửa sổ mới xuống phải nếu trùng góc với một cửa sổ đang hiện.
    fn cascade(&self, mut g: Geo, area: Geo) -> Geo {
        for _ in 0..12 {
            let taken = self
                .entries
                .iter()
                .filter(|e| !e.minimized)
                .filter_map(|e| e.geo)
                .any(|o| (o.x - g.x).abs() < CASCADE / 2 && (o.y - g.y).abs() < CASCADE / 2);
            if !taken {
                break;
            }
            g.x += CASCADE;
            g.y += CASCADE;
            if g.right() > area.right() || g.bottom() > area.bottom() {
                g.x = area.x + CASCADE;
                g.y = area.y + CASCADE;
            }
        }
        clamp(g, area)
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

    #[test]
    fn new_window_waits_for_first_commit_then_centers() {
        let mut f = Floating::new();
        f.add_new(1);
        assert!(placed(&mut f).is_empty(), "chưa vẽ thì chưa hiện");
        assert_eq!(f.focused(), Some(1));
        assert!(f.committed(1, 800, 600, AREA));
        assert_eq!(placed(&mut f), vec![(1, Geo::new(400, 167, 800, 600))]);
        // Cửa sổ thứ hai cùng cỡ: lệch xuống phải thay vì nằm đè đúng chỗ.
        f.add_new(2);
        f.committed(2, 800, 600, AREA);
        assert_eq!(f.geo(2), Some(Geo::new(432, 199, 800, 600)));
        assert_eq!(f.focused(), Some(2));
    }

    #[test]
    fn raise_minimize_and_cycle() {
        let mut f = Floating::new();
        for id in 1..=3 {
            f.add_new(id);
            f.committed(id, 400, 300, AREA);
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
        f.add_new(1);
        f.committed(1, 800, 600, AREA);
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
    fn resize_from_left_keeps_right_edge() {
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, 800, 600, AREA);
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
    fn maximize_fills_area_and_restores() {
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, 800, 600, AREA);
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
    fn moving_away_and_back_restores_place() {
        let mut f = Floating::new();
        f.add_new(1);
        f.committed(1, 700, 500, AREA);
        f.move_to(1, 50, 60, AREA);
        assert!(f.remove(1));
        assert!(f.is_empty());
        f.add_moved(1, AREA);
        assert_eq!(f.geo(1), Some(Geo::new(50, 60, 700, 500)));
        // Cửa sổ chưa từng ở đây: cỡ 60% × 70% vùng, giữa vùng.
        f.add_moved(2, AREA);
        assert_eq!(f.geo(2), Some(Geo::new(320, 164, 960, 606)));
        assert_eq!(placed(&mut f).last(), Some(&(2, Geo::new(320, 164, 960, 606))));
    }
}
