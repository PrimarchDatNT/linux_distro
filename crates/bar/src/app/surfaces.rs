//! Các bề mặt của thanh bar: bar, trung tâm điều khiển, menu ứng dụng, bảng mức (OSD). Mở, đóng,
//! vẽ rồi gắn ảnh vào bề mặt (wl_shm, tỉ lệ lẻ qua viewport).

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use smithay_client_toolkit::compositor::Region as WlRegionObj;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::client::protocol::wl_shm;
use smithay_client_toolkit::reexports::client::QueueHandle;
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerSurface,
};
use smithay_client_toolkit::shm::slot::SlotPool;

use platform::secret::wipe_string;
use ui_kit::wl::{self, NoEvents};

use crate::model::apps;
use crate::services::apps as app_files;
use crate::ui::bar::{self as bar_ui, Frame, HEIGHT};
use crate::services::icons::{self, IconFinder};
use crate::ui::launcher::{self, Launcher};
use crate::ui::osd::{self, Osd};
use crate::ui::panel::{self};

use super::*;

/// Mức ưu tiên đọc đĩa: lớp "idle" chỉ được phục vụ khi không ai khác cần đĩa; lớp thường, mức giữa
/// như mọi chương trình. BFQ (bộ lập lịch CachyOS đặt cho ổ quay) và mq-deadline đều theo các lớp này.
const IO_IDLE: libc::c_long = 3 << 13;
const IO_NORMAL: libc::c_long = 2 << 13 | 4;

/// Đặt mức ưu tiên đọc đĩa cho luồng `tid` (0: luồng đang chạy).
fn set_io_priority(tid: libc::pid_t, prio: libc::c_long) {
    const IOPRIO_WHO_PROCESS: libc::c_long = 1;
    // An toàn: lời gọi hệ thống chỉ đổi mức ưu tiên đọc đĩa của một luồng, không đụng tới bộ nhớ nào.
    unsafe {
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid as libc::c_long, prio);
    }
}

/// Vẽ bề mặt trong suốt (bấm ra ngoài bảng/menu là đóng): một điểm ảnh trong suốt giãn ra cả màn
/// hình nếu có viewport, không thì ảnh trong suốt đúng cỡ.
pub(super) fn fill_transparent(pool: &mut SlotPool, layer: &LayerSurface, viewport: Option<&WpViewport>, size: (u32, u32)) {
    let (w, h) = (size.0.max(1) as i32, size.1.max(1) as i32);
    let (bw, bh) = if viewport.is_some() { (1, 1) } else { (w, h) };
    if let Ok((buffer, data)) = pool.create_buffer(bw, bh, bw * 4, wl_shm::Format::Argb8888) {
        data.fill(0);
        let surface = layer.wl_surface();
        if let Some(vp) = viewport {
            vp.set_destination(w, h);
        }
        surface.damage_buffer(0, 0, bw, bh);
        if buffer.attach_to(surface).is_ok() {
            layer.commit();
        }
    }
}

impl Bar {
    /// Đọc biểu tượng cho các app chưa có trên tab (mỗi app_id một lần, ở cỡ đúng tỉ lệ màn hình).
    /// App chỉ ra biểu tượng chung (vừa cài, danh sách app đọc lúc bar mở chưa có nó, hoặc biểu tượng
    /// cài sau khi cửa sổ đã mở) được tìm lại mỗi khi nó mở cửa sổ mới: đọc lại danh sách app ở luồng nền.
    pub(super) fn load_tab_icons(&mut self) {
        let px = (bar_ui::TAB_ICON * self.scale).round() as u32;
        if px != self.tab_icon_px {
            self.tab_icons.clear();
            self.tab_icon_px = px;
        }
        let finder = self.tab_icon_finder.get_or_insert_with(IconFinder::for_apps);
        let mut retry = false;
        for win in &self.state.windows {
            let new_window = self.tab_icon_seen.insert(win.id);
            if !self.tab_icons.contains_key(&win.app_id) {
                let (icon, own) = finder.load_app_icon_own(&win.app_id, &self.app_icon_names, px);
                if !own && self.tab_icon_misses.insert(win.app_id.clone()) {
                    retry = true;
                }
                self.tab_icons.insert(win.app_id.clone(), icon);
            } else if new_window && self.tab_icon_misses.contains(&win.app_id) {
                retry = true;
            }
        }
        let open: HashSet<u64> = self.state.windows.iter().map(|w| w.id).collect();
        self.tab_icon_seen.retain(|id| open.contains(id));
        // lúc bar vừa mở, danh sách app đầu tiên còn đang đọc: xong nó tự tìm lại biểu tượng
        if retry && !self.app_icon_names.is_empty() {
            self.reload_apps();
        }
    }

    /// Một phần bar đọc lúc mở đã xong (spinner trên bar; bộ hẹn giờ của nó vẽ lại).
    pub(super) fn startup_done(&mut self, part: Part) {
        self.startup.mark(part);
    }

    /// Đọc lại danh sách app ở luồng nền (xong thì `apps_loaded`), nhiều nhất 10 giây một lần.
    fn reload_apps(&mut self) {
        let now = Instant::now();
        if self.apps_reload_at.is_some_and(|t| now.duration_since(t) < Duration::from_secs(10)) {
            return;
        }
        self.apps_reload_at = Some(now);
        let tx = self.loaded_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Loaded::Apps(app_files::load_all()));
        });
    }

    /// Bỏ biểu tượng tab đã đọc, cả danh sách thư mục của các theme (thư mục biểu tượng mới tạo cũng có):
    /// lần vẽ sau tìm lại theo tên biểu tượng mới nhất.
    fn reset_tab_icons(&mut self) {
        self.tab_icons.clear();
        self.tab_icon_misses.clear();
        self.tab_icon_finder = None;
    }

    /// Compositor báo tỉ lệ lẻ mới cho thanh bar: vẽ lại mọi bề mặt (các bảng dùng chung tỉ lệ này).
    pub(super) fn scale_changed(&mut self, _: &WpFractionalScaleV1, scale: f32) {
        if scale != self.scale {
            self.scale = scale;
            self.redraw_all();
        }
    }

    /// Vẽ lại mọi bề mặt đang mở (đổi tỉ lệ, đổi màu nhấn).
    pub(super) fn redraw_all(&mut self) {
        self.draw();
        self.draw_panel();
        self.draw_osd();
        self.draw_launcher();
    }

    pub(super) fn draw(&mut self) {
        if !self.configured || self.width == 0 {
            return;
        }
        self.load_tab_icons();
        // Nút clipboard tô nền khi trang Clipboard đang mở (`draw_panel` vẽ lại bar khi đổi).
        self.clip_button_open = self.panel.is_some() && self.ui.page == panel::Page::Clipboard;
        let now = self.started.elapsed();
        let startup = self.startup.visible(now).then(|| crate::model::startup::Startup::dots(now));
        let frame = Frame {
            state: &self.state,
            clock: &self.clock,
            hover: self.hover,
            system: &self.system,
            panel_open: self.panel.is_some(),
            tray: &self.tray_items,
            clipboard: self.clip.available().then_some(self.clip_button_open),
            tab_scroll: self.tab_scroll,
            reveal_focused: self.reveal_focused,
            names: &self.app_names,
            tab_icons: &self.tab_icons,
            startup,
        };
        let (canvas, regions, layout) = bar_ui::draw(&mut self.fonts, &frame, self.width, self.scale);
        self.regions = regions;
        // Nhớ chỗ đang cuộn của dải tab (đã giới hạn, đã đưa cửa sổ vừa chọn vào tầm nhìn).
        (self.tab_scroll, self.tab_page) = match layout {
            bar_ui::TabLayout::Scroll { first, count } => (first, count),
            _ => (0, 0),
        };
        self.reveal_focused = false;
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::opaque_buffer(&mut self.pool, &canvas) else { return };
        let surface = self.layer.wl_surface();
        wl::set_scale(surface, self.viewport.as_ref(), (self.width as i32, HEIGHT as i32), self.scale);
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            self.layer.commit();
        }
    }

    /// Vẽ lại trung tâm điều khiển (nếu đang mở). Nội dung đổi chiều cao thì xin compositor cỡ mới.
    /// Cả trung tâm điều khiển cần vẽ lại (một lần, sau loạt sự kiện đang chờ).
    pub(super) fn invalidate_panel(&mut self) {
        self.panel_dirty = PanelDirty::Full;
    }

    /// Chỉ state của thành phần `component` đổi: vẽ lại riêng nó (sau loạt sự kiện đang chờ).
    pub(super) fn invalidate_component(&mut self, component: panel::Component) {
        match &mut self.panel_dirty {
            PanelDirty::Clean => self.panel_dirty = PanelDirty::Components(vec![component]),
            PanelDirty::Components(list) if !list.contains(&component) => list.push(component),
            _ => {}
        }
    }

    /// Vẽ phần trung tâm điều khiển đang chờ vẽ lại (`panel_dirty`).
    pub(super) fn flush_panel(&mut self) {
        match std::mem::take(&mut self.panel_dirty) {
            PanelDirty::Clean => {}
            PanelDirty::Full => self.draw_panel(),
            PanelDirty::Components(list) => self.draw_panel_components(&list),
        }
    }

    /// Vẽ lại riêng các thành phần `list` trên ảnh đang hiện, gửi compositor ảnh mới chỉ báo đổi vùng
    /// của chúng. Chưa có ảnh vẽ ở tỉ lệ này, hay thành phần không có trên trang đang xem: vẽ cả bảng.
    fn draw_panel_components(&mut self, list: &[panel::Component]) {
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let slots: Option<Vec<panel::Slot>> = self
            .panel
            .as_ref()
            .filter(|v| v.configured)
            .and_then(|v| v.frame.as_ref())
            .filter(|f| f.scale == scale)
            .and_then(|f| list.iter().map(|c| f.components.iter().find(|s| s.component == *c).copied()).collect());
        let Some(slots) = slots else { return self.draw_panel() };
        let Some(view) = self.panel.as_mut() else { return };
        let Some(frame) = view.frame.as_mut() else { return };
        let extra = panel::Extra {
            clip: &self.clip.history,
            clip_available: self.clip.available(),
            night: &self.state.night_light,
            outputs: &self.outputs,
            state: &self.state,
            names: &self.app_names,
            icons: &self.tab_icons,
        };
        let mut damage = Vec::with_capacity(slots.len());
        for slot in slots {
            let rect = panel::redraw_component(&mut self.fonts, &mut frame.canvas, slot, &self.system, &extra, &self.ui, scale);
            crate::ui::popup_argb_rows(&frame.canvas, scale, panel::RADIUS, rect.y as u32..rect.y as u32 + rect.h, &mut frame.argb);
            damage.push(rect);
        }
        let (w, h) = (frame.canvas.width as i32, frame.canvas.height as i32);
        let Some(buffer) = wl::argb_buffer(&mut self.pool, &frame.argb, w, h) else { return };
        let surface = view.layer.wl_surface();
        for r in damage {
            surface.damage_buffer(r.x, r.y, r.w as i32, r.h as i32);
        }
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }

    pub(super) fn draw_panel(&mut self) {
        self.panel_dirty = PanelDirty::Clean;
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let Some(view) = self.panel.as_mut() else { return };
        if !view.configured {
            return;
        }
        let today = chrono::Local::now().date_naive();
        let menu = self
            .tray_menu
            .as_ref()
            .filter(|(key, _)| self.ui.tray_key.as_ref() == Some(key))
            .map(|(_, items)| items.as_slice());
        let extra = panel::Extra {
            clip: &self.clip.history,
            clip_available: self.clip.available(),
            night: &self.state.night_light,
            outputs: &self.outputs,
            state: &self.state,
            names: &self.app_names,
            icons: &self.tab_icons,
        };
        let drawn = panel::draw(&mut self.fonts, &self.system, &self.tray_items, menu, self.player.as_ref(), &extra, &self.ui, today, scale);
        view.regions = drawn.regions;
        let height = drawn.height as u32;
        let width = drawn.width as u32;
        if height != view.height || width != view.width {
            (view.width, view.height) = (width, height);
            view.layer.set_size(width, height);
        }
        let argb = crate::ui::popup_argb(&drawn.canvas, scale, panel::RADIUS);
        let (w, h) = (drawn.canvas.width as i32, drawn.canvas.height as i32);
        let Some(buffer) = wl::argb_buffer(&mut self.pool, &argb, w, h) else { return };
        let surface = view.layer.wl_surface();
        wl::set_scale(surface, view.viewport.as_ref(), (width as i32, height as i32), scale);
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
        view.frame = Some(PanelFrame { canvas: drawn.canvas, argb, components: drawn.components, scale });
        // Vừa vào / ra trang Clipboard: nút clipboard trên bar đổi nền.
        if (self.ui.page == panel::Page::Clipboard) != self.clip_button_open {
            self.draw();
        }
    }

    pub(super) fn open_panel(&mut self, qh: &QueueHandle<Self>) {
        self.open_panel_at(qh, None);
    }

    /// Mở bảng: ở góc phải (trung tâm điều khiển), hay bung xuống từ điểm `left` (pixel logic, tính
    /// từ mép trái màn hình) với bề rộng của menu tab.
    pub(super) fn open_panel_at(&mut self, qh: &QueueHandle<Self>, left: Option<i32>) {
        if self.panel.is_some() {
            return;
        }
        self.close_launcher();
        // Ô Display ở trang chính ghi chế độ màn hình đang dùng.
        self.request_outputs();
        let catcher_surface = self.compositor.create_surface(qh);
        let catcher_viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&catcher_surface, qh, NoEvents));
        let catcher = self.layer_shell.create_layer_surface(qh, catcher_surface, Layer::Top, Some("bar-catcher"), None);
        catcher.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        catcher.set_exclusive_zone(-1);
        catcher.set_keyboard_interactivity(KeyboardInteractivity::None);
        catcher.commit();

        let surface = self.compositor.create_surface(qh);
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, qh, NoEvents));
        let layer = self.layer_shell.create_layer_surface(qh, surface, Layer::Overlay, Some("bar-panel"), None);
        let width = match left {
            Some(x) => {
                layer.set_anchor(Anchor::TOP | Anchor::LEFT);
                layer.set_margin(PANEL_GAP, 0, 0, x);
                panel::MENU_WIDTH
            }
            None => {
                layer.set_anchor(Anchor::TOP | Anchor::RIGHT);
                layer.set_margin(PANEL_GAP, PANEL_RIGHT, 0, 0);
                panel::WIDTH
            }
        } as u32;
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        // Chiều cao đúng biết sau lần vẽ đầu; xin tạm, vẽ xong sẽ xin lại.
        layer.set_size(width, 400);
        layer.commit();

        self.ui = panel::Ui::default();
        // Vừa đổi chế độ màn hình, còn đang chờ giữ: mở thẳng trang Display để còn bấm Keep.
        if let Some(deadline) = self.display_deadline {
            self.ui.page = panel::Page::Display;
            self.ui.display_confirm = Some(deadline.saturating_duration_since(Instant::now()).as_secs_f64().round() as u32);
        }
        self.panel = Some(PanelView {
            layer,
            viewport,
            configured: false,
            width,
            height: 400,
            regions: Vec::new(),
            catcher,
            catcher_viewport,
            slider: None,
            frame: None,
        });
        self.draw();
    }

    pub(super) fn close_panel(&mut self) {
        if let Some(view) = self.panel.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
            if let Some(vp) = view.catcher_viewport {
                vp.destroy();
            }
        }
        wipe_string(&mut self.password);
        self.ui = panel::Ui::default();
        self.draw();
    }

    /// Danh sách app đọc xong ở luồng nền (lúc bar mở, lúc mở menu ứng dụng, lúc tìm lại biểu tượng
    /// tab): tên và biểu tượng cho tab, danh sách cho menu. Tab đã vẽ trước đó thì tìm lại biểu tượng
    /// (app vừa cài hiện đúng hình); menu đang mở thì lọc lại, giữ dòng đang chọn.
    pub(super) fn apps_loaded(&mut self, all: Vec<App>) {
        self.startup_done(Part::Apps);
        self.app_names = apps::name_map(&all);
        self.app_icon_names = apps::icon_map(&all);
        if !self.menu_icons_warming {
            self.menu_icons_warming = true;
            self.warm_menu_icons(&all);
        }
        let selected = self.menu.results.get(self.menu.selected).and_then(|&i| self.apps.get(i)).map(|a| a.id.clone());
        self.apps = all;
        // `results` trỏ vào danh sách app: đổi danh sách là lọc lại, kể cả khi menu đang đóng
        self.menu.refresh(&self.apps, &self.app_counts);
        if let Some(pos) = selected.and_then(|id| self.menu.results.iter().position(|&i| self.apps[i].id == id)) {
            self.menu.move_by(pos as i32);
        }
        self.draw_launcher();
        self.reset_tab_icons();
        self.draw();
    }

    /// Tìm trước biểu tượng menu của mọi app ở luồng nền, theo thứ tự menu hiện lúc mở, và đọc luôn
    /// file ảnh vào bộ nhớ đệm của hệ thống: lần bấm Super đầu tiên sau khi vào phiên không phải duyệt
    /// theme biểu tượng trên đĩa còn nguội (vài giây trên ổ cứng quay). Kết quả gửi về từng đợt, trang
    /// đầu của menu trước. Luồng này chỉ đọc đĩa khi đĩa rảnh, không làm chậm app người dùng đang mở;
    /// menu mở lúc nó chưa xong thì được đọc như thường (`open_launcher`). Ảnh chỉ được vẽ khi dòng đó
    /// hiện trên menu.
    fn warm_menu_icons(&self, all: &[App]) {
        let mut seen = HashSet::new();
        let names: Vec<String> = apps::search(all, "", &self.app_counts)
            .into_iter()
            .map(|i| all[i].icon.clone())
            .filter(|n| !n.is_empty() && seen.insert(n.clone()))
            .collect();
        let want = (launcher::ICON * ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some())).round() as u32;
        let (tx, tid) = (self.loaded_tx.clone(), self.menu_icons_tid.clone());
        std::thread::spawn(move || {
            // An toàn: gettid chỉ trả về mã của luồng này.
            tid.store(unsafe { libc::gettid() }, Ordering::Relaxed);
            set_io_priority(0, IO_IDLE);
            let mut finder = IconFinder::for_menu();
            let mut found = Vec::new();
            for (n, name) in names.into_iter().enumerate() {
                let path = finder.find(&name, None, want);
                if let Some(path) = &path {
                    let _ = std::fs::read(path);
                }
                found.push((name, path));
                if n + 1 == launcher::ROWS || found.len() == 32 {
                    let _ = tx.send(Loaded::MenuIcons(std::mem::take(&mut found), None));
                }
            }
            tid.store(0, Ordering::Relaxed);
            let _ = tx.send(Loaded::MenuIcons(found, Some(finder)));
        });
    }

    /// Một đợt biểu tượng menu luồng nền tìm ra (đợt cuối kèm bộ tìm): menu đang mở thì vẽ lại.
    pub(super) fn menu_icons_found(&mut self, found: Vec<(String, Option<PathBuf>)>, finder: Option<IconFinder>) {
        self.menu_icon_paths.extend(found);
        if finder.is_some() {
            self.icon_finder = finder;
            self.startup_done(Part::AppIcons);
        }
        self.draw_launcher();
    }

    /// Mở menu ứng dụng ngay với danh sách app đã có, đóng trung tâm điều khiển. Danh sách được đọc
    /// lại ở luồng nền (app vừa cài cũng có, xong thì menu tự cập nhật): đọc lại ngay lúc bấm thì lần
    /// bấm đầu sau khi vào phiên phải đợi vài giây trên ổ cứng quay.
    pub(super) fn open_launcher(&mut self) {
        if self.launcher.is_some() {
            return;
        }
        self.close_panel();
        // Chưa có danh sách: lần đọc đầu tiên lúc bar mở còn đang chạy, menu báo đang tải. Nó gửi số
        // lần mở trước danh sách app, nên lúc mở được app thì đã có số lần mở (không ghi đè file).
        if !self.apps.is_empty() {
            self.reload_apps();
        }
        // Luồng nền còn đang tìm biểu tượng (chỉ đọc đĩa khi đĩa rảnh): giờ người dùng đang đợi nó.
        let tid = self.menu_icons_tid.load(Ordering::Relaxed);
        if tid > 0 {
            set_io_priority(tid, IO_NORMAL);
        }
        self.menu = Launcher::default();
        self.menu.refresh(&self.apps, &self.app_counts);
        let qh = self.qh.clone();
        let catcher_surface = self.compositor.create_surface(&qh);
        let catcher_viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&catcher_surface, &qh, NoEvents));
        let catcher = self.layer_shell.create_layer_surface(&qh, catcher_surface, Layer::Top, Some("bar-launcher-catcher"), None);
        catcher.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        catcher.set_exclusive_zone(-1);
        catcher.set_keyboard_interactivity(KeyboardInteractivity::None);
        catcher.commit();
        let surface = self.compositor.create_surface(&qh);
        let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, NoEvents));
        let layer = self.layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("bar-launcher"), None);
        layer.set_anchor(Anchor::TOP);
        layer.set_margin(self.launcher_margin(), 0, 0, 0);
        layer.set_size(launcher::WIDTH as u32, launcher::HEIGHT as u32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.commit();
        self.launcher = Some(LauncherView { layer, viewport, configured: false, catcher, catcher_viewport });
    }

    /// Khoảng cách từ mép trên màn hình tới menu: ở khoảng một phần sáu chiều cao (như KRunner,
    /// Spotlight: ô tìm kiếm ngang tầm mắt, danh sách thả xuống dưới).
    pub(super) fn launcher_margin(&self) -> i32 {
        let height = self.output_state.outputs().next().and_then(|o| self.output_state.info(&o)).and_then(|i| i.logical_size);
        match height {
            Some((_, h)) if h > 0 => (h / 6).max(HEIGHT as i32 + 8).min((h - launcher::HEIGHT as i32).max(0)),
            _ => 120,
        }
    }

    pub(super) fn close_launcher(&mut self) {
        if let Some(view) = self.launcher.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
            if let Some(vp) = view.catcher_viewport {
                vp.destroy();
            }
        }
    }

    pub(super) fn draw_launcher(&mut self) {
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let Some(view) = self.launcher.as_ref() else { return };
        if !view.configured {
            return;
        }
        // Biểu tượng của các dòng đang thấy, nhớ lại theo tên. File ảnh do luồng nền tìm trước (đã nằm
        // trong bộ nhớ đệm); tên nó chưa tìm tới thì tạm vẽ chữ cái đầu, không duyệt theme trên luồng
        // này (menu đứng hình vài giây khi đĩa còn nguội), nó tìm ra thì vẽ lại. App có sau lần tìm đó
        // thì dùng bộ tìm nó gửi về lúc xong (đã nhớ thư mục các theme).
        let want = (launcher::ICON * scale).round() as u32;
        for i in self.menu.visible() {
            let app = &self.apps[self.menu.results[i]];
            if self.app_icons.contains_key(&app.icon) {
                continue;
            }
            let icon = if app.icon.is_empty() {
                None
            } else if let Some(path) = self.menu_icon_paths.get(&app.icon) {
                path.as_deref().and_then(|p| icons::load_path(p, want))
            } else if let Some(finder) = self.icon_finder.as_mut() {
                finder.load(&app.icon, None, want)
            } else {
                continue;
            };
            self.app_icons.insert(app.icon.clone(), icon);
        }
        let canvas = launcher::draw(&mut self.fonts, &self.apps, &self.menu, &self.app_icons, scale);
        let argb = crate::ui::popup_argb(&canvas, scale, launcher::RADIUS);
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::argb_buffer(&mut self.pool, &argb, w, h) else { return };
        let surface = view.layer.wl_surface();
        wl::set_scale(surface, view.viewport.as_ref(), (launcher::WIDTH as i32, launcher::HEIGHT as i32), scale);
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }

    /// Hiện (hoặc cập nhật) bảng mức, hẹn giờ ẩn.
    pub(super) fn show_osd(&mut self, shown: Osd) {
        let until = Instant::now() + OSD_TIMEOUT;
        match self.osd.as_mut() {
            Some(view) => {
                view.shown = shown;
                view.until = until;
                self.draw_osd();
            }
            None => {
                let qh = self.qh.clone();
                let surface = self.compositor.create_surface(&qh);
                let viewport = self.viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, NoEvents));
                // Không nhận chuột: bấm xuyên qua bảng xuống cửa sổ bên dưới.
                if let Ok(region) = WlRegionObj::new(&self.compositor) {
                    surface.set_input_region(Some(region.wl_region()));
                }
                let layer = self.layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("bar-osd"), None);
                layer.set_anchor(Anchor::BOTTOM);
                layer.set_margin(0, 0, self.osd_margin(), 0);
                layer.set_size(osd::WIDTH as u32, osd::HEIGHT as u32);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.commit();
                self.osd = Some(OsdView { layer, viewport, configured: false, shown, until });
            }
        }
        if !self.osd_timer {
            self.osd_timer = true;
            let inserted = self.loop_handle.insert_source(Timer::from_deadline(until), |_, _, bar| {
                let Some(until) = bar.osd.as_ref().map(|v| v.until) else {
                    bar.osd_timer = false;
                    return TimeoutAction::Drop;
                };
                if Instant::now() < until {
                    return TimeoutAction::ToInstant(until);
                }
                bar.close_osd();
                bar.osd_timer = false;
                TimeoutAction::Drop
            });
            if inserted.is_err() {
                self.osd_timer = false;
            }
        }
    }

    /// Khoảng cách từ mép dưới màn hình tới bảng mức: tâm bảng ở 2/3 chiều cao màn hình (như KDE).
    pub(super) fn osd_margin(&self) -> i32 {
        let height = self.output_state.outputs().next().and_then(|o| self.output_state.info(&o)).and_then(|i| i.logical_size);
        match height {
            Some((_, h)) if h > 0 => (h / 3 - osd::HEIGHT as i32 / 2).max(0),
            _ => osd::MARGIN_BOTTOM,
        }
    }

    pub(super) fn close_osd(&mut self) {
        if let Some(view) = self.osd.take() {
            if let Some(vp) = view.viewport {
                vp.destroy();
            }
        }
    }

    pub(super) fn draw_osd(&mut self) {
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let Some(view) = self.osd.as_ref() else { return };
        if !view.configured {
            return;
        }
        let canvas = osd::draw(&mut self.fonts, &view.shown, scale);
        let argb = crate::ui::popup_argb(&canvas, scale, osd::RADIUS);
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Some(buffer) = wl::argb_buffer(&mut self.pool, &argb, w, h) else { return };
        let surface = view.layer.wl_surface();
        wl::set_scale(surface, view.viewport.as_ref(), (osd::WIDTH as i32, osd::HEIGHT as i32), scale);
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            view.layer.commit();
        }
    }
}
