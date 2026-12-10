//! Bấm trên thanh bar và trong trung tâm điều khiển (Wi-Fi, Bluetooth, Night Light, clipboard, thanh
//! trượt, lịch, nút nguồn, khay ứng dụng, menu của app); trạng thái máy và khay mới từ các luồng chạy nền.

use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::client::QueueHandle;
use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use smithay_client_toolkit::seat::pointer::PointerEventKind;

use platform::input::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use platform::secret::wipe_string;

use crate::model::scroll::axis_amount;
use crate::ui::bar::{self as bar_ui, Hit};
use crate::model::player::Command as PlayerCommand;
use crate::ui::panel::{self, PRegion, Page, PanelHit, Power};
use crate::model::system::{Action, System};
use crate::model::tray::{TrayAction, TrayUpdate};

use super::*;
use super::media::predict;

impl Bar {
    pub(super) fn click(&mut self, hit: Hit, qh: &QueueHandle<Self>) {
        let cmd = match hit {
            Hit::Desk(d) => ipc::Command::Desk { desk: d },
            Hit::Tab(id) => ipc::Command::Activate { id },
            Hit::Close(id) => ipc::Command::Close { id },
            Hit::Apps => {
                self.toggle_launcher();
                return;
            }
            Hit::Clipboard => {
                self.toggle_clipboard();
                return;
            }
            Hit::TabsBack | Hit::TabsForward => {
                // Một trang: số tab đang thấy trừ một (tab cuối / đầu cũ vẫn còn thấy làm mốc).
                let page = self.tab_page.saturating_sub(1).max(1);
                self.tab_scroll = if hit == Hit::TabsBack { self.tab_scroll.saturating_sub(page) } else { self.tab_scroll + page };
                self.draw();
                return;
            }
            Hit::Lock => ipc::Command::Lock,
            Hit::Tray(_) => return,
            Hit::Controls => {
                if self.panel.is_some() {
                    self.close_panel();
                } else {
                    self.open_panel(qh);
                }
                return;
            }
        };
        self.link.send(cmd);
    }

    /// Bấm phải vào tab: menu của cửa sổ đó bung ngay dưới tab (`x0`: mép trái của tab, pixel logic).
    pub(super) fn open_tab_menu(&mut self, id: u64, x0: f32, qh: &QueueHandle<Self>) {
        if self.panel.is_some() {
            let same = self.ui.page == Page::TabMenu && self.ui.tab_menu == Some(id);
            self.close_panel();
            if same {
                return;
            }
        }
        // Không tràn ra ngoài mép phải màn hình.
        let max_x = (self.width as f32 - panel::MENU_WIDTH - 4.0).max(4.0);
        self.open_panel_at(qh, Some(x0.clamp(4.0, max_x).round() as i32));
        self.ui.page = Page::TabMenu;
        self.ui.tab_menu = Some(id);
        // Esc đóng luôn, không về trang chính.
        self.ui.direct = true;
        self.draw_panel();
    }

    /// Một mục trong menu của tab: gửi lệnh cho compositor rồi đóng menu.
    fn tab_action(&mut self, action: panel::TabAction) {
        let Some(id) = self.ui.tab_menu else { return };
        match action {
            panel::TabAction::MoveTo(desk) => self.link.send(ipc::Command::MoveWindow { id, desk }),
            panel::TabAction::Minimize => self.link.send(ipc::Command::Minimize { id }),
            panel::TabAction::Close => self.link.send(ipc::Command::Close { id }),
            panel::TabAction::CloseApp => {
                let app = self.state.windows.iter().find(|w| w.id == id).map(|w| w.app_id.clone());
                let ids: Vec<u64> = self.state.windows.iter().filter(|w| Some(&w.app_id) == app.as_ref()).map(|w| w.id).collect();
                for id in ids {
                    self.link.send(ipc::Command::Close { id });
                }
            }
        }
        self.close_panel();
    }

    /// Bấm phải vào nút `‹ N` / `N ›`: mở bảng thẳng vào trang Windows (mọi cửa sổ của desktop đang
    /// xem), hay đóng nếu đang mở trang đó.
    pub(super) fn toggle_windows(&mut self, qh: &QueueHandle<Self>) {
        if self.panel.is_some() && self.ui.page == Page::Windows {
            self.close_panel();
            return;
        }
        let was_open = self.panel.is_some();
        self.open_panel(qh);
        self.ui.page = Page::Windows;
        self.ui.direct = !was_open;
        self.draw_panel();
    }

    /// Đặt giá trị thanh trượt theo vị trí con trỏ, gửi việc cho backend. Chỉ thanh đó được vẽ lại
    /// (thành phần riêng của bảng), một lần sau loạt sự kiện chuột đang chờ (`flush_panel`): vẽ cả
    /// bảng theo mỗi lần rê thì trên máy yếu thanh trượt tụt lại sau con trỏ.
    pub(super) fn slide(&mut self, region: PRegion, x: f32) {
        let v = panel::slider_value(&region, x);
        match region.hit {
            PanelHit::Volume => {
                let shown = bar_audio(self.system.audio);
                if let Some(a) = self.system.audio.as_mut() {
                    a.volume = v;
                }
                // Mức đọc từ máy giữa lúc kéo là mức của lần đặt trước: đừng để nó kéo thanh lùi lại.
                self.media_hold = Some(Instant::now() + MEDIA_HOLD);
                self.backend.send(Action::SetVolume(v));
                self.invalidate_component(panel::Component::Volume);
                // Biểu tượng loa trên thanh bar đổi theo nấc mức: chỉ khi đó mới vẽ lại thanh bar.
                if bar_audio(self.system.audio) != shown {
                    self.draw();
                }
            }
            PanelHit::Brightness => {
                self.system.brightness = Some(v.max(0.02));
                self.media_hold = Some(Instant::now() + MEDIA_HOLD);
                self.backend.send(Action::SetBrightness(v));
                self.invalidate_component(panel::Component::Brightness);
            }
            PanelHit::NightTemp => {
                // Mỗi nấc 100 K; chỉ gửi khi đổi nấc.
                let (lo, hi) = (panel::NIGHT_MIN as f32, panel::NIGHT_MAX as f32);
                let kelvin = ((lo + v * (hi - lo)) / 100.0).round() as u32 * 100;
                if kelvin != self.state.night_light.temperature {
                    self.state.night_light.temperature = kelvin;
                    self.night_hold = Some(Instant::now() + MEDIA_HOLD);
                    self.link.send(ipc::Command::NightTemperature { kelvin });
                    self.invalidate_component(panel::Component::NightTemp);
                    self.invalidate_component(panel::Component::NightStatus);
                }
            }
            _ => {}
        }
    }

    /// Bật / tắt Night Light: đổi ngay trên giao diện, compositor báo lại trạng thái thật.
    fn toggle_night(&mut self) {
        let night = &mut self.state.night_light;
        if !night.available {
            return;
        }
        night.enabled = !night.enabled;
        self.link.send(ipc::Command::NightLight { on: night.enabled });
    }

    /// Chuột trên thanh bar: rê (tô chỗ dưới con trỏ), bấm, lăn trên dải tab (cuộn) hay trên biểu
    /// tượng app trong khay (chuyển cho app).
    pub(super) fn bar_pointer(&mut self, kind: &PointerEventKind, x: f32, qh: &QueueHandle<Self>) {
        match *kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                let hover = bar_ui::hit_test(&self.regions, x);
                if hover != self.hover {
                    self.hover = hover;
                    self.draw();
                }
            }
            PointerEventKind::Leave { .. } => {
                if self.hover.take().is_some() {
                    self.draw();
                }
            }
            PointerEventKind::Press { button, .. } => self.bar_press(button, x, qh),
            // Lăn chuột trên dải tab đang phải cuộn: mỗi nấc một tab (bàn di chuột: cộng dồn).
            PointerEventKind::Axis { vertical, horizontal, .. }
                if self.tab_page > 0
                    && matches!(bar_ui::hit_test(&self.regions, x), Some(Hit::Tab(_) | Hit::TabsBack | Hit::TabsForward)) =>
            {
                let amount = axis_amount(vertical.value120, vertical.discrete, vertical.absolute)
                    + axis_amount(horizontal.value120, horizontal.discrete, horizontal.absolute);
                self.tab_scroll_acc += amount / 120.0;
                let steps = self.tab_scroll_acc.trunc();
                if steps != 0.0 {
                    self.tab_scroll_acc -= steps;
                    self.tab_scroll = (self.tab_scroll as i64 + steps as i64).max(0) as usize;
                    self.draw();
                    self.hover = bar_ui::hit_test(&self.regions, x);
                }
            }
            PointerEventKind::Axis { vertical, horizontal, .. } => {
                // Cuộn chuột trên biểu tượng app: chuyển cho app (ví dụ đổi âm lượng).
                if let Some(Hit::Tray(i)) = bar_ui::hit_test(&self.regions, x) {
                    if let Some(item) = self.tray_items.get(i) {
                        let amount = [vertical, horizontal].map(|a| axis_amount(a.value120, a.discrete, a.absolute));
                        for (delta, horizontal) in self.tray_scroll.add(&item.key, amount) {
                            self.tray.send(TrayAction::Scroll { key: item.key.clone(), delta, horizontal });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Bấm nút chuột `button` trên thanh bar.
    fn bar_press(&mut self, button: u32, x: f32, qh: &QueueHandle<Self>) {
        match bar_ui::hit_test(&self.regions, x) {
            Some(Hit::Tray(i)) => self.tray_click(i, button, x, qh),
            // Bấm phải vào nút ở hai đầu dải tab: danh sách mọi cửa sổ.
            Some(Hit::TabsBack | Hit::TabsForward) if button == BTN_RIGHT => self.toggle_windows(qh),
            // Bấm giữa vào tab: đóng cửa sổ (như tab của trình duyệt).
            Some(Hit::Tab(id)) if button == BTN_MIDDLE => self.link.send(ipc::Command::Close { id }),
            // Bấm phải vào tab (cả nút đóng của nó): menu của cửa sổ, bung dưới tab.
            Some(Hit::Tab(id) | Hit::Close(id)) if button == BTN_RIGHT => {
                let x0 = self.regions.iter().find(|r| r.hit == Hit::Tab(id)).map_or(x, |r| r.x0);
                self.open_tab_menu(id, x0, qh);
            }
            Some(hit) if button == BTN_LEFT => self.click(hit, qh),
            _ => {}
        }
    }

    /// Chuột trên trung tâm điều khiển: rê (kéo thanh trượt đang giữ, hay tô chỗ dưới con trỏ), bấm,
    /// thả, lăn danh sách clipboard.
    pub(super) fn panel_pointer(&mut self, kind: &PointerEventKind, x: f32, y: f32) {
        let Some(view) = self.panel.as_mut() else { return };
        match *kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                if let Some(region) = view.slider {
                    self.slide(region, x);
                    return;
                }
                let hover = panel::hit_test(&view.regions, x, y);
                if hover != self.ui.hover {
                    self.ui.hover = hover;
                    self.draw_panel();
                }
            }
            PointerEventKind::Leave { .. } => {
                view.slider = None;
                if self.ui.hover.take().is_some() {
                    self.draw_panel();
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } => {
                if let Some(hit) = panel::hit_test(&view.regions, x, y) {
                    self.panel_click(hit, x);
                }
            }
            PointerEventKind::Release { button: BTN_LEFT, .. } => view.slider = None,
            // Cuộn danh sách clipboard: một nấc bánh xe (hoặc chừng 15 đơn vị bàn di chuột) là một dòng.
            PointerEventKind::Axis { vertical, .. } if self.ui.page == Page::Clipboard => {
                self.clip_scroll_acc += axis_amount(vertical.value120, vertical.discrete, vertical.absolute) / 120.0;
                let rows = self.clip_scroll_acc.trunc();
                if rows != 0.0 {
                    self.clip_scroll_acc -= rows;
                    let len = self.clip_results().len();
                    panel::clipboard::scroll(&mut self.ui, len, rows as i32);
                    self.draw_panel();
                    if let Some(view) = self.panel.as_ref() {
                        self.ui.hover = panel::hit_test(&view.regions, x, y);
                    }
                    self.draw_panel();
                }
            }
            _ => {}
        }
    }

    /// Bấm trong trung tâm điều khiển: chuyển cho phần của bảng chứa chỗ bấm, rồi vẽ lại bảng (việc
    /// vừa bấm đã đóng bảng thì `draw_panel` không vẽ gì).
    pub(super) fn panel_click(&mut self, hit: PanelHit, x: f32) {
        match hit {
            PanelHit::WifiToggle | PanelHit::WifiOpen | PanelHit::Network(_) | PanelHit::PasswordConnect | PanelHit::PasswordCancel => {
                self.wifi_click(hit)
            }
            PanelHit::BtToggle | PanelHit::BtOpen | PanelHit::Device(_) => self.bluetooth_click(hit),
            PanelHit::NightToggle => self.toggle_night(),
            PanelHit::NightOpen => self.ui.page = Page::NightLight,
            PanelHit::Switch => self.page_switch(),
            PanelHit::Scan => self.page_scan(),
            PanelHit::DisplayOpen
            | PanelHit::DisplayScale(..)
            | PanelHit::DisplayRate(..)
            | PanelHit::DisplayResolution(..)
            | PanelHit::DisplayKeep
            | PanelHit::DisplayRevert => self.display_click(hit),
            PanelHit::AccentOpen | PanelHit::AccentPreset(_) | PanelHit::AccentField | PanelHit::AccentApply => self.accent_click(hit),
            PanelHit::ClipOpen
            | PanelHit::ClipItem(_)
            | PanelHit::ClipDelete(_)
            | PanelHit::ClipClear
            | PanelHit::ClipStar(_)
            | PanelHit::ClipQr(_)
            | PanelHit::ClipEdit(_)
            | PanelHit::ClipShowAll
            | PanelHit::ClipShowStarred
            | PanelHit::ClipQrCopy
            | PanelHit::ClipEditSave
            | PanelHit::ClipEditCancel => self.clip_click(hit),
            PanelHit::Window(_) | PanelHit::WindowClose(_) | PanelHit::TabMenu(_) => self.window_click(hit),
            PanelHit::TrayItem(i) => self.tray_item_click(i),
            PanelHit::MenuItem(id) => self.tray_menu_click(id),
            PanelHit::Mute => self.backend.send(Action::ToggleMute),
            PanelHit::MediaPrev | PanelHit::MediaPlayPause | PanelHit::MediaNext => self.media_button(hit),
            PanelHit::Volume | PanelHit::Brightness | PanelHit::NightTemp => self.start_slide(hit, x),
            PanelHit::MonthPrev => self.ui.month -= 1,
            PanelHit::MonthNext => self.ui.month += 1,
            PanelHit::MonthToday => self.ui.month = 0,
            PanelHit::Power(p) => self.power(p),
            PanelHit::Back => self.back(),
        }
        self.draw_panel();
    }

    /// Ô Wi-Fi và trang Wi-Fi: bật / tắt, mở trang (tìm lại mạng ngay), bấm một mạng, ô mật khẩu.
    fn wifi_click(&mut self, hit: PanelHit) {
        match hit {
            PanelHit::WifiToggle => self.toggle_wifi(),
            PanelHit::WifiOpen => {
                self.ui.page = Page::Wifi;
                self.backend.send(Action::ScanWifi);
            }
            PanelHit::Network(i) => self.network_click(i),
            PanelHit::PasswordConnect => self.submit_password(),
            PanelHit::PasswordCancel => {
                self.ui.password = None;
                wipe_string(&mut self.password);
            }
            _ => {}
        }
    }

    /// Bấm một mạng: mạng đang dùng thì ngắt; mạng có mật khẩu chưa lưu thì hỏi mật khẩu; còn lại thì
    /// kết nối.
    fn network_click(&mut self, i: usize) {
        let Some(net) = self.system.wifi.as_ref().and_then(|w| w.networks.get(i)).cloned() else { return };
        if net.active {
            self.backend.send(Action::DisconnectWifi);
        } else if net.secure && !net.saved {
            wipe_string(&mut self.password);
            self.ui.password = Some((net.ssid, 0));
        } else {
            self.backend.send(Action::ConnectWifi { ssid: net.ssid, password: None });
        }
    }

    /// Ô Bluetooth và trang Bluetooth: bật / tắt, mở trang, bấm một thiết bị (ngắt nếu đang nối, nối nếu
    /// đã ghép đôi, chưa thì ghép đôi).
    fn bluetooth_click(&mut self, hit: PanelHit) {
        match hit {
            PanelHit::BtToggle => self.toggle_bluetooth(),
            PanelHit::BtOpen => self.ui.page = Page::Bluetooth,
            PanelHit::Device(i) => {
                let Some(d) = self.system.bluetooth.as_ref().and_then(|b| b.devices.get(i)).cloned() else { return };
                let action = match (d.paired, d.connected) {
                    (_, true) => Action::DisconnectBt(d.mac),
                    (true, false) => Action::ConnectBt(d.mac),
                    (false, false) => Action::PairBt(d.mac),
                };
                self.backend.send(action);
            }
            _ => {}
        }
    }

    fn toggle_wifi(&mut self) {
        let on = self.system.wifi.as_ref().is_some_and(|w| w.enabled);
        self.backend.send(Action::SetWifi(!on));
    }

    fn toggle_bluetooth(&mut self) {
        let on = self.system.bluetooth.as_ref().is_some_and(|b| b.powered);
        self.backend.send(Action::SetBluetooth(!on));
    }

    /// Công tắc bật / tắt ở đầu trang Wi-Fi, Bluetooth, Night Light.
    fn page_switch(&mut self) {
        match self.ui.page {
            Page::Wifi => self.toggle_wifi(),
            Page::Bluetooth => self.toggle_bluetooth(),
            Page::NightLight => self.toggle_night(),
            Page::Main | Page::Tray | Page::Clipboard | Page::Display | Page::Accent | Page::Windows | Page::TabMenu => {}
        }
    }

    /// Nút tìm lại mạng / tìm thiết bị ở đầu trang Wi-Fi, Bluetooth.
    fn page_scan(&mut self) {
        match self.ui.page {
            Page::Wifi => self.backend.send(Action::ScanWifi),
            Page::Bluetooth => self.backend.send(Action::ScanBluetooth),
            Page::Main | Page::Tray | Page::NightLight | Page::Clipboard | Page::Display | Page::Accent | Page::Windows | Page::TabMenu => {}
        }
    }

    /// Trang Windows (chuyển tới cửa sổ rồi đóng bảng, như bấm tab; đóng cửa sổ) và menu của tab.
    fn window_click(&mut self, hit: PanelHit) {
        match hit {
            PanelHit::Window(id) => {
                self.link.send(ipc::Command::Activate { id });
                self.close_panel();
            }
            PanelHit::WindowClose(id) => self.link.send(ipc::Command::Close { id }),
            PanelHit::TabMenu(action) => self.tab_action(action),
            _ => {}
        }
    }

    /// Một app trong mục "Background apps": có menu thì mở menu của nó trong bảng, không thì nhờ app
    /// tự làm việc của nó (thường là hiện cửa sổ) rồi đóng bảng.
    fn tray_item_click(&mut self, i: usize) {
        let Some(item) = self.tray_items.get(i).cloned() else { return };
        if item.has_menu {
            self.ui.page = Page::Tray;
            self.ui.tray_key = Some(item.key.clone());
            self.ui.menu_path.clear();
            self.tray_menu = None;
            self.tray.send(TrayAction::OpenMenu { key: item.key });
        } else {
            self.tray.send(TrayAction::Activate { key: item.key, x: 0, y: 0 });
            self.close_panel();
        }
    }

    /// Một mục trong menu của app: có menu con thì vào menu con, không thì app tự làm việc của nó (mở
    /// cửa sổ, thoát…) và bảng đóng như menu.
    fn tray_menu_click(&mut self, id: i32) {
        let Some(key) = self.ui.tray_key.clone() else { return };
        let has_children = self.tray_menu.as_ref().is_some_and(|(_, items)| {
            panel::submenu(items, &self.ui.menu_path).iter().any(|m| m.id == id && !m.children.is_empty())
        });
        if has_children {
            self.ui.menu_path.push(id);
        } else {
            self.tray.send(TrayAction::MenuEvent { key, id });
            self.close_panel();
        }
    }

    /// Nút lùi / phát-dừng / tiếp của ô "đang phát": đổi ngay trên giao diện, gửi cho trình phát.
    fn media_button(&mut self, hit: PanelHit) {
        let cmd = match hit {
            PanelHit::MediaPrev => PlayerCommand::Previous,
            PanelHit::MediaNext => PlayerCommand::Next,
            _ => PlayerCommand::PlayPause,
        };
        if let Some(p) = self.player.as_mut() {
            predict(p, cmd);
            self.mpris.send(cmd);
        }
    }

    /// Bấm vào một thanh trượt: bắt đầu kéo nó, và đặt giá trị theo chỗ bấm.
    fn start_slide(&mut self, hit: PanelHit, x: f32) {
        let region = self.panel.as_ref().and_then(|v| v.regions.iter().find(|r| r.hit == hit).copied());
        if let (Some(view), Some(region)) = (self.panel.as_mut(), region) {
            view.slider = Some(region);
            self.slide(region, x);
        }
    }

    /// Lùi một bước: thoát ô mật khẩu, menu con, trang con.
    pub(super) fn back(&mut self) {
        if self.ui.page == Page::Clipboard && self.ui.clip_view != panel::ClipView::List {
            self.clip_back_to_list();
        } else if self.ui.page == Page::Accent && self.ui.accent_input.is_some() {
            // Thôi gõ mã màu, vẫn ở trang chọn màu.
            self.ui.accent_input = None;
        } else if self.ui.password.is_some() {
            self.ui.password = None;
            wipe_string(&mut self.password);
        } else if self.ui.page == Page::Tray && self.ui.menu_path.pop().is_some() {
            // đã lùi ra menu cha
        } else {
            self.ui.page = Page::Main;
            self.ui.tray_key = None;
            self.tray_menu = None;
        }
    }

    pub(super) fn submit_password(&mut self) {
        let Some((ssid, _)) = self.ui.password.take() else { return };
        let password = std::mem::take(&mut self.password);
        self.backend.send(Action::ConnectWifi { ssid, password: Some(password) });
    }

    /// Nút nguồn. Đăng xuất, khởi động lại, tắt máy phải bấm hai lần (lần đầu nút đỏ lên 4 giây).
    pub(super) fn power(&mut self, p: Power) {
        if p.needs_confirm() && self.ui.confirm != Some(p) {
            self.ui.confirm = Some(p);
            let timer = Timer::from_duration(Duration::from_secs(4));
            let _ = self.loop_handle.insert_source(timer, move |_, _, bar| {
                if bar.ui.confirm == Some(p) {
                    bar.ui.confirm = None;
                    bar.draw_panel();
                }
                TimeoutAction::Drop
            });
            return;
        }
        self.ui.confirm = None;
        match p {
            Power::Lock => self.link.send(ipc::Command::Lock),
            Power::ScreenOff => self.link.send(ipc::Command::ScreenOff),
            Power::Logout => self.link.send(ipc::Command::Quit),
            Power::Suspend => self.backend.send(Action::Suspend),
            Power::Reboot => self.backend.send(Action::Reboot),
            Power::PowerOff => self.backend.send(Action::PowerOff),
        }
        self.close_panel();
    }

    pub(super) fn panel_key(&mut self, event: &KeyEvent) {
        if self.panel.is_none() {
            return;
        }
        let k = event.keysym;
        if self.ui.page == Page::Clipboard && self.clip_key(event) {
            // Đã chọn một mục: bảng đã đóng.
            if self.panel.is_some() {
                self.draw_panel();
            }
            return;
        }
        if self.ui.page == Page::Accent && self.accent_key(event) {
            self.draw_panel();
            return;
        }
        if k == Keysym::Escape {
            // Bảng mở thẳng vào trang con (Super+V): Esc đóng luôn.
            if (self.ui.page == Page::Main || self.ui.direct) && self.ui.password.is_none() {
                self.close_panel();
                return;
            }
            self.back();
        } else if self.ui.password.is_some() {
            if k == Keysym::Return || k == Keysym::KP_Enter {
                self.submit_password();
            } else if k == Keysym::BackSpace {
                self.password.pop();
            } else if let Some(text) = event.utf8.as_deref().filter(|t| !t.chars().any(char::is_control)) {
                self.password.push_str(text);
            } else {
                return;
            }
            let n = self.password.chars().count();
            if let Some((_, count)) = self.ui.password.as_mut() {
                *count = n;
            }
        } else {
            return;
        }
        self.draw_panel();
    }

    pub(super) fn system_changed(&mut self, mut system: System) {
        self.startup_done(Part::System);
        // Vừa bấm phím âm lượng / độ sáng: mức đọc được lúc này có thể là mức trước khi đổi.
        if self.media_hold.is_some_and(|t| Instant::now() < t) {
            system.audio = self.system.audio.clone();
            system.mic_muted = self.system.mic_muted;
            system.brightness = self.system.brightness;
            system.backlight_max = self.system.backlight_max;
        }
        // Mạng đang nhập mật khẩu vừa kết nối được: thôi hiện ô nhập.
        let mut layout_changed = false;
        if let Some((ssid, _)) = &self.ui.password {
            if system.wifi.as_ref().and_then(|w| w.active()).is_some_and(|n| n.ssid == *ssid) {
                self.ui.password = None;
                wipe_string(&mut self.password);
                layout_changed = true;
            }
        }
        let old = std::mem::replace(&mut self.system, system);
        let new = self.system.clone();
        // Như recomposition: chỉ vẽ lại phần đọc state vừa đổi. Âm lượng, độ sáng là thành phần riêng
        // của bảng (trên thanh bar chỉ có biểu tượng loa); đổi gì khác thì vẽ lại cả bảng và thanh bar.
        // Đang kéo thanh trượt, backend báo về sau mỗi lần đặt mức mà không có gì mới: không vẽ gì.
        let mut rest = new.clone();
        rest.audio = old.audio;
        rest.brightness = old.brightness;
        if layout_changed || rest != old {
            self.draw();
            self.invalidate_panel();
            return;
        }
        if bar_audio(new.audio) != bar_audio(old.audio) {
            self.draw();
        }
        let audio = (new.audio != old.audio, new.audio.is_some() == old.audio.is_some());
        let brightness = (new.brightness != old.brightness, new.brightness.is_some() == old.brightness.is_some());
        for ((changed, same_layout), component) in [(audio, panel::Component::Volume), (brightness, panel::Component::Brightness)] {
            match (changed, same_layout) {
                (false, _) => {}
                (true, true) => self.invalidate_component(component),
                // Thanh trượt hiện ra hay biến mất: các hàng dưới dịch chỗ, vẽ lại cả bảng.
                (true, false) => self.invalidate_panel(),
            }
        }
    }

    pub(super) fn tray_changed(&mut self, update: TrayUpdate) {
        match update {
            TrayUpdate::Items(items) => {
                self.startup_done(Part::Tray);
                // App đang xem menu vừa thoát: về trang chính.
                if let Some(key) = &self.ui.tray_key {
                    if !items.iter().any(|t| t.key == *key) {
                        self.ui.page = Page::Main;
                        self.ui.tray_key = None;
                        self.tray_menu = None;
                    }
                }
                self.tray_items = items;
            }
            TrayUpdate::Menu { key, items } => self.tray_menu = Some((key, items)),
            // Vừa bấm biểu tượng của app: compositor đưa cửa sổ của nó ra trước (kể cả ở desktop khác).
            TrayUpdate::Activated { pid } => self.link.send(ipc::Command::FocusPid { pid }),
        }
        self.draw();
        self.draw_panel();
    }

    /// Mở bảng điều khiển ở trang menu của app `key`.
    pub(super) fn open_tray_menu(&mut self, key: String, qh: &QueueHandle<Self>) {
        self.open_panel(qh);
        self.ui.page = Page::Tray;
        self.ui.tray_key = Some(key.clone());
        self.ui.menu_path.clear();
        self.tray_menu = None;
        self.tray.send(TrayAction::OpenMenu { key });
        self.draw_panel();
    }

    /// Bấm biểu tượng app trên thanh bar: trái để mở app (hoặc menu, nếu app chỉ có menu), phải để
    /// mở menu trong bảng điều khiển, giữa để làm việc phụ của app.
    pub(super) fn tray_click(&mut self, i: usize, button: u32, x: f32, qh: &QueueHandle<Self>) {
        let Some(item) = self.tray_items.get(i).cloned() else { return };
        let (x, y) = (x.round() as i32, 0);
        match button {
            BTN_LEFT if !item.item_is_menu => self.tray.send(TrayAction::Activate { key: item.key, x, y }),
            BTN_LEFT | BTN_RIGHT if item.has_menu => {
                if self.panel.is_some() && self.ui.tray_key.as_ref() == Some(&item.key) {
                    self.close_panel();
                } else {
                    self.open_tray_menu(item.key, qh);
                }
            }
            BTN_RIGHT | BTN_MIDDLE => self.tray.send(TrayAction::Secondary { key: item.key, x, y }),
            _ => {}
        }
    }
}

/// Phần của âm lượng thanh bar hiện: biểu tượng loa (theo nấc mức) và có tắt tiếng không.
fn bar_audio(audio: Option<crate::model::system::Audio>) -> Option<(&'static str, bool)> {
    audio.map(|a| (crate::ui::glyphs::volume_icon(a.volume, a.muted), a.muted))
}
