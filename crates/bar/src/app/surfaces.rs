//! Các bề mặt của thanh bar: bar, trung tâm điều khiển, menu ứng dụng, bảng mức (OSD). Mở, đóng,
//! vẽ rồi gắn ảnh vào bề mặt (wl_shm, tỉ lệ lẻ qua viewport).

use std::collections::HashSet;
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
use crate::services::icons::IconFinder;
use crate::ui::launcher::{self, Launcher};
use crate::ui::osd::{self, Osd};
use crate::ui::panel::{self};

use super::*;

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

    /// Đọc lại danh sách app ở luồng nền (xong thì `apps_loaded`), nhiều nhất 10 giây một lần.
    fn reload_apps(&mut self) {
        let now = Instant::now();
        if self.apps_reload_at.is_some_and(|t| now.duration_since(t) < Duration::from_secs(10)) {
            return;
        }
        self.apps_reload_at = Some(now);
        let tx = self.apps_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(app_files::load_all());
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
    pub(super) fn draw_panel(&mut self) {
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

    /// Danh sách app đọc xong ở luồng nền (lúc bar vừa mở): tên và biểu tượng cho tab. Tab đã vẽ
    /// trước đó (chưa biết tên biểu tượng của app) thì tìm lại biểu tượng.
    pub(super) fn apps_loaded(&mut self, all: &[App]) {
        self.app_names = apps::name_map(all);
        self.app_icon_names = apps::icon_map(all);
        self.reset_tab_icons();
        self.draw();
    }

    /// Mở menu ứng dụng: đọc lại danh sách app (app vừa cài cũng có), đóng trung tâm điều khiển.
    pub(super) fn open_launcher(&mut self) {
        if self.launcher.is_some() {
            return;
        }
        self.close_panel();
        self.apps = app_files::load_all();
        self.app_names = apps::name_map(&self.apps);
        // biểu tượng tab cũng theo danh sách mới (trước chỉ đổi tên): app vừa cài hiện đúng hình
        self.app_icon_names = apps::icon_map(&self.apps);
        self.reset_tab_icons();
        self.app_counts = app_files::load_counts();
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
        // Biểu tượng của các dòng đang thấy: lần đầu phải duyệt theme, sau đó nhớ lại.
        let want = (launcher::ICON * scale).round() as u32;
        let finder = self.icon_finder.get_or_insert_with(IconFinder::for_menu);
        for i in self.menu.visible() {
            let app = &self.apps[self.menu.results[i]];
            if !self.app_icons.contains_key(&app.icon) {
                let icon = if app.icon.is_empty() { None } else { finder.load(&app.icon, None, want) };
                self.app_icons.insert(app.icon.clone(), icon);
            }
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
