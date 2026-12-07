//! Lịch sử clipboard trên Wayland: thanh bar là một trình quản lý clipboard (như Klipper) qua giao
//! thức ext-data-control của compositor.
//!
//! - Clipboard đổi (app chép): đọc nội dung chính và các định dạng phụ (HTML, danh sách tệp…) qua
//!   pipe ở luồng riêng (`services::clipboard`), thêm vào lịch sử (`model::clipboard`), lưu xuống đĩa.
//! - Clipboard trống (app vừa chép đã đóng, hay mới đăng nhập): bar đặt lại mục mới nhất, nên vẫn
//!   dán được (Klipper cũng làm vậy).
//! - Chọn một mục trong lịch sử: bar giữ nội dung đó trong clipboard, app dán thì bar gửi qua pipe.
//! - Chỉ đọc clipboard thường (Ctrl+C), không đọc vùng chọn để dán bằng nút giữa chuột.
//! - Trên trang Clipboard: ghim mục, xem mã QR của mục chữ (chép ra ảnh được), sửa chữ của một mục.
//! - Số mục tối đa: `clipboard-history = N` trong `~/.config/tre/config` (đọc lúc bar mở).

use std::os::fd::{AsFd, OwnedFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::client::globals::GlobalList;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle, event_created_child};
use smithay_client_toolkit::reexports::protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

use crate::model::clipboard::{self as model, Entry, History};
use crate::model::editor::{Editor, MAX_EDIT};
use crate::services::clipboard::{self as io, Store};
use crate::ui::panel::{self, ClipView, Page, PanelHit};

use super::Bar;

/// Không đặt lại clipboard trống quá một lần trong chừng này (phòng vòng lặp với app lạ).
const RESTORE_GAP: Duration = Duration::from_secs(1);

/// Việc từ các luồng của clipboard gửi về vòng lặp sự kiện.
pub(super) enum ClipEvent {
    /// Lịch sử đã lưu đọc xong.
    Loaded(Vec<Entry>),
    /// Đọc xong nội dung lần đổi clipboard thứ `generation`. `take_over`: bar giữ clipboard thay app
    /// (app đưa ra chữ mà không gửi được, bar đưa lại đủ mọi kiểu của app, có cả chữ).
    Read { generation: u64, entry: Option<Entry>, take_over: bool },
}

pub(super) struct Clip {
    manager: Option<ExtDataControlManagerV1>,
    device: Option<ExtDataControlDeviceV1>,
    /// Nội dung bar đang giữ trong clipboard.
    source: Option<(ExtDataControlSourceV1, Entry)>,
    pub history: History,
    /// Đã đọc xong lịch sử đã lưu (trước đó không ghi đè file).
    loaded: bool,
    /// Đếm số lần clipboard đổi: kết quả đọc của lần cũ thì bỏ.
    generation: u64,
    /// Clipboard đang trống.
    empty: bool,
    last_restore: Option<Instant>,
    store: Store,
    tx: Sender<ClipEvent>,
}

impl Clip {
    /// Gắn với compositor (nếu có ext-data-control) và mở luồng đọc / ghi lịch sử.
    pub(super) fn new(globals: &GlobalList, qh: &QueueHandle<Bar>, tx: Sender<ClipEvent>) -> Self {
        let manager = globals.bind::<ExtDataControlManagerV1, _, _>(qh, 1..=1, ManagerData).ok();
        if manager.is_none() {
            eprintln!("Compositor không có ext-data-control: không có lịch sử clipboard.");
        }
        let loaded_tx = tx.clone();
        let store = Store::spawn(move |items| {
            let _ = loaded_tx.send(ClipEvent::Loaded(items));
        });
        let mut history = History::default();
        let configured = platform::xdg::app_config_dir()
            .and_then(|d| std::fs::read_to_string(d.join("config")).ok())
            .and_then(|t| model::max_items_from_config(&t));
        if let Some(max) = configured {
            history.set_max(max);
        }
        Self {
            manager,
            device: None,
            source: None,
            history,
            loaded: false,
            generation: 0,
            empty: false,
            last_restore: None,
            store,
            tx,
        }
    }

    pub(super) fn available(&self) -> bool {
        self.manager.is_some()
    }

    fn save(&self) {
        if self.loaded {
            self.store.save(&self.history.items);
        }
    }
}

impl Bar {
    /// Theo dõi clipboard của `seat` (seat đầu tiên compositor báo).
    pub(super) fn clip_attach(&mut self, seat: &WlSeat) {
        if self.clip.device.is_some() {
            return;
        }
        if let Some(manager) = &self.clip.manager {
            self.clip.device = Some(manager.get_data_device(seat, &self.qh, DeviceData));
        }
    }

    pub(super) fn clip_event(&mut self, event: ClipEvent) {
        match event {
            ClipEvent::Loaded(items) => {
                self.startup_done(crate::model::startup::Part::Clipboard);
                // Mục chép trong lúc đang đọc đứng trước mục đã lưu.
                let fresh = std::mem::take(&mut self.clip.history.items);
                self.clip.history.items = items;
                let max = self.clip.history.max;
                self.clip.history.set_max(max);
                for e in fresh.into_iter().rev() {
                    self.clip.history.push(e);
                }
                self.clip.loaded = true;
                self.clip.save();
                self.clip_restore();
            }
            ClipEvent::Read { generation, entry, take_over } => {
                if generation != self.clip.generation {
                    return;
                }
                let Some(entry) = entry else { return };
                if take_over {
                    self.clip_offer(entry.clone());
                }
                if self.clip.history.push(entry) {
                    self.clip.save();
                }
            }
        }
        if self.panel.is_some() {
            self.draw_panel();
        }
    }

    /// Clipboard vừa đổi sang `offer` (`None`: trống).
    fn clip_selection(&mut self, offer: Option<ExtDataControlOfferV1>) {
        self.clip.generation += 1;
        let Some(offer) = offer else {
            self.clip.empty = true;
            self.clip_restore();
            return;
        };
        self.clip.empty = false;
        let mimes = offer.data::<OfferData>().map(|d| d.mimes.lock().expect("khoá kiểu dữ liệu").clone()).unwrap_or_default();
        if let Some(plan) = model::plan(&mimes) {
            // Mỗi kiểu một pipe: xin hết một lượt, luồng đọc lần lượt theo đúng thứ tự đã xin.
            let request = |mime: &str| -> Option<OwnedFd> {
                let (reader, writer) = std::io::pipe().map_err(|e| eprintln!("Không tạo được pipe để đọc clipboard: {e}")).ok()?;
                offer.receive(mime.to_string(), writer.as_fd());
                Some(OwnedFd::from(reader))
            };
            if let Some(primary) = request(plan.primary.mime()) {
                let extras: Vec<(String, OwnedFd)> = plan.extras.iter().filter_map(|m| Some((m.clone(), request(m)?))).collect();
                let (generation, tx, want) = (self.clip.generation, self.clip.tx.clone(), plan.primary);
                let spawned = std::thread::Builder::new().name("clipboard-read".into()).spawn(move || {
                    let copied = io::read_entry((want, primary), extras);
                    // Chữ app đưa ra mà rỗng (lấy từ danh sách tệp): bar giữ clipboard để app khác
                    // dán ra được đường dẫn, nếu bar đưa lại đủ mọi kiểu của app.
                    let take_over = copied.as_ref().is_some_and(|c| c.text_from_files && c.entry.covers(&mimes));
                    let _ = tx.send(ClipEvent::Read { generation, entry: copied.map(|c| c.entry), take_over });
                });
                if let Err(e) = spawned {
                    eprintln!("Không mở được luồng đọc clipboard: {e}");
                }
            }
        }
        offer.destroy();
    }

    /// Clipboard trống: đặt lại mục mới nhất (khi lịch sử đã nạp, và không vừa đặt xong).
    fn clip_restore(&mut self) {
        if !self.clip.empty || !self.clip.loaded || self.clip.device.is_none() {
            return;
        }
        if self.clip.last_restore.is_some_and(|t| t.elapsed() < RESTORE_GAP) {
            return;
        }
        let Some(entry) = self.clip.history.items.first().cloned() else { return };
        self.clip.last_restore = Some(Instant::now());
        self.clip_offer(entry);
    }

    /// Bar giữ `entry` trong clipboard (đủ các định dạng đã lưu).
    fn clip_offer(&mut self, entry: Entry) {
        let (Some(manager), Some(device)) = (&self.clip.manager, &self.clip.device) else { return };
        let source = manager.create_data_source(&self.qh, SourceData);
        for mime in entry.mimes() {
            source.offer(mime);
        }
        device.set_selection(Some(&source));
        if let Some((old, _)) = self.clip.source.replace((source, Entry { thumb: None, ..entry })) {
            old.destroy();
        }
        self.clip.empty = false;
    }

    /// App hỏi nội dung bar đang giữ, kiểu `mime`: ghi vào pipe ở luồng riêng.
    fn clip_send(&mut self, source: &ExtDataControlSourceV1, mime: String, fd: OwnedFd) {
        let data = self.clip.source.as_ref().filter(|(s, _)| s == source).and_then(|(_, e)| e.bytes_for(&mime));
        let Some(data) = data else { return };
        let spawned = std::thread::Builder::new().name("clipboard-write".into()).spawn(move || io::write_all(fd, &data));
        if let Err(e) = spawned {
            eprintln!("Không mở được luồng gửi clipboard: {e}");
        }
    }

    /// Clipboard đã sang tay app khác.
    fn clip_cancelled(&mut self, source: &ExtDataControlSourceV1) {
        if self.clip.source.as_ref().is_some_and(|(s, _)| s == source) {
            self.clip.source = None;
        }
        source.destroy();
    }

    /// Chọn mục `i` trong lịch sử: đặt lại vào clipboard, đưa lên đầu, đóng bảng.
    pub(super) fn clip_pick(&mut self, i: usize) {
        let Some(entry) = self.clip.history.items.get(i).cloned() else { return };
        self.clip.history.promote(i);
        self.clip.save();
        self.clip_offer(entry);
        self.close_panel();
    }

    /// Xoá mục `i` khỏi lịch sử (không đổi clipboard đang có).
    pub(super) fn clip_delete(&mut self, i: usize) {
        self.clip.history.remove(i);
        self.clip.save();
        let len = self.clip_results().len();
        panel::clipboard::move_selection(&mut self.ui, len, 0);
        panel::clipboard::scroll(&mut self.ui, len, 0);
    }

    /// Các mục đang hiện trong danh sách (theo chữ tìm và lọc "Starred").
    pub(super) fn clip_results(&self) -> Vec<usize> {
        self.clip.history.filter(&self.ui.clip_query, self.ui.clip_starred)
    }

    /// Xoá hết lịch sử trừ mục đã ghim; clipboard đang là thứ vừa xoá (của bar) thì xoá luôn.
    /// Bấm trên trang Clipboard (hay ô Clipboard của trang chính).
    pub(super) fn clip_click(&mut self, hit: PanelHit) {
        match hit {
            PanelHit::ClipOpen => self.open_clipboard_page(),
            // Chọn một mục: bảng đóng.
            PanelHit::ClipItem(i) => self.clip_pick(i),
            PanelHit::ClipDelete(i) => self.clip_delete(i),
            PanelHit::ClipClear => self.clip_clear_button(),
            PanelHit::ClipStar(i) => self.clip_toggle_star(i),
            PanelHit::ClipQr(i) => self.clip_show_qr(i),
            PanelHit::ClipEdit(i) => self.clip_start_edit(i),
            PanelHit::ClipShowAll => self.clip_show_starred(false),
            PanelHit::ClipShowStarred => self.clip_show_starred(true),
            PanelHit::ClipQrCopy => self.clip_copy_qr(),
            PanelHit::ClipEditSave => self.clip_save_edit(),
            PanelHit::ClipEditCancel => self.clip_back_to_list(),
            _ => {}
        }
    }

    /// Nút xoá hết: như nút nguồn, bấm lần hai trong 4 giây mới xoá.
    fn clip_clear_button(&mut self) {
        if self.ui.clip_confirm_clear {
            self.ui.clip_confirm_clear = false;
            self.clip_clear();
            return;
        }
        self.ui.clip_confirm_clear = true;
        let timer = Timer::from_duration(Duration::from_secs(4));
        let _ = self.loop_handle.insert_source(timer, |_, _, bar| {
            if bar.ui.clip_confirm_clear {
                bar.ui.clip_confirm_clear = false;
                bar.draw_panel();
            }
            TimeoutAction::Drop
        });
    }

    pub(super) fn clip_clear(&mut self) {
        self.clip.history.clear();
        self.clip.save();
        let kept = self.clip.source.as_ref().is_some_and(|(_, e)| self.clip.history.items.iter().any(|h| h.content == e.content));
        if !kept {
            if let Some((source, _)) = self.clip.source.take() {
                if let Some(device) = &self.clip.device {
                    device.set_selection(None);
                }
                source.destroy();
            }
        }
        self.ui.clip_selected = 0;
        self.ui.clip_scroll = 0;
    }

    /// Ghim / bỏ ghim mục `i`.
    pub(super) fn clip_toggle_star(&mut self, i: usize) {
        self.clip.history.toggle_star(i);
        self.clip.save();
        if self.ui.clip_starred && !self.clip.history.any_starred() {
            self.ui.clip_starred = false;
        }
        let len = self.clip_results().len();
        panel::clipboard::move_selection(&mut self.ui, len, 0);
    }

    /// Lọc mọi mục / chỉ mục đã ghim.
    pub(super) fn clip_show_starred(&mut self, starred: bool) {
        self.ui.clip_starred = starred;
        self.ui.clip_selected = 0;
        self.ui.clip_scroll = 0;
    }

    /// Xem mã QR của mục `i`.
    pub(super) fn clip_show_qr(&mut self, i: usize) {
        self.ui.clip_view = ClipView::Qr(i);
        self.ui.clip_note = None;
    }

    /// Chép mã QR đang xem ra dạng ảnh (đặt vào clipboard, không thêm vào lịch sử).
    pub(super) fn clip_copy_qr(&mut self) {
        let ClipView::Qr(i) = self.ui.clip_view else { return };
        let Some(model::Content::Text(text)) = self.clip.history.items.get(i).map(|e| e.content.clone()) else { return };
        let Some(qr) = crate::model::qr::Qr::encode(&text) else { return };
        match io::image_entry(std::sync::Arc::from(io::qr_png(&qr, 8))) {
            Some(entry) => {
                self.clip_offer(entry);
                self.ui.clip_note = Some("QR code copied as an image".into());
            }
            None => self.ui.clip_note = Some("Could not make the image".into()),
        }
    }

    /// Bắt đầu sửa mục `i` (chỉ chữ thường, không quá dài).
    pub(super) fn clip_start_edit(&mut self, i: usize) {
        let Some(entry) = self.clip.history.items.get(i) else { return };
        let model::Content::Text(text) = &entry.content else { return };
        if text.len() > MAX_EDIT {
            self.ui.clip_note = Some("Too long to edit here".into());
            return;
        }
        self.ui.clip_edit = Some(Editor::new(i, text.clone()));
        self.ui.clip_view = ClipView::Edit;
        self.ui.clip_note = None;
    }

    /// Lưu chữ đã sửa; mục đang trong clipboard thì đặt lại chữ mới vào clipboard.
    pub(super) fn clip_save_edit(&mut self) {
        let Some(ed) = self.ui.clip_edit.take() else { return };
        self.ui.clip_view = ClipView::List;
        let unchanged = matches!(self.clip.history.items.get(ed.index).map(|e| &e.content), Some(model::Content::Text(t)) if *t == ed.text);
        if unchanged || model::text_from_bytes(ed.text.as_bytes()).is_none() {
            return;
        }
        if let Some(i) = self.clip.history.set_text(ed.index, ed.text) {
            self.clip.save();
            if i == 0 {
                if let Some(entry) = self.clip.history.items.first().cloned() {
                    self.clip_offer(entry);
                }
            }
            let pos = self.clip_results().iter().position(|&x| x == i).unwrap_or(0);
            let len = self.clip_results().len();
            self.ui.clip_selected = pos;
            panel::clipboard::move_selection(&mut self.ui, len, 0);
        }
    }

    /// Về danh sách từ trang mã QR hay trang sửa (bỏ chữ đang sửa).
    pub(super) fn clip_back_to_list(&mut self) {
        self.ui.clip_view = ClipView::List;
        self.ui.clip_edit = None;
        self.ui.clip_note = None;
    }

    /// Super+V (compositor báo): mở bảng thẳng vào trang Clipboard, hay đóng nếu đang mở trang đó.
    pub(super) fn toggle_clipboard(&mut self) {
        if self.panel.is_some() && self.ui.page == Page::Clipboard {
            self.close_panel();
            return;
        }
        let was_open = self.panel.is_some();
        let qh = self.qh.clone();
        self.open_panel(&qh);
        self.open_clipboard_page();
        self.ui.direct = !was_open;
        self.draw_panel();
    }

    pub(super) fn open_clipboard_page(&mut self) {
        self.ui.page = Page::Clipboard;
        self.ui.clip_query.clear();
        self.ui.clip_selected = 0;
        self.ui.clip_scroll = 0;
        self.ui.clip_confirm_clear = false;
        self.ui.clip_view = ClipView::List;
        self.ui.clip_starred = false;
        self.ui.clip_edit = None;
        self.ui.clip_note = None;
    }

    /// Phím trên trang Clipboard; `true` nếu đã dùng phím đó.
    pub(super) fn clip_key(&mut self, event: &smithay_client_toolkit::seat::keyboard::KeyEvent) -> bool {
        use smithay_client_toolkit::seat::keyboard::Keysym;
        match self.ui.clip_view {
            ClipView::Edit => return self.clip_edit_key(event),
            ClipView::Qr(_) => {
                match event.keysym {
                    Keysym::Escape | Keysym::BackSpace => self.clip_back_to_list(),
                    Keysym::c | Keysym::C if self.mods.ctrl => self.clip_copy_qr(),
                    _ => return false,
                }
                return true;
            }
            ClipView::List => {}
        }
        // Gõ phím khác thì thôi lời báo cũ.
        self.ui.clip_note = None;
        let results = self.clip_results();
        let k = event.keysym;
        match k {
            Keysym::Up | Keysym::KP_Up => panel::clipboard::move_selection(&mut self.ui, results.len(), -1),
            Keysym::Down | Keysym::KP_Down => panel::clipboard::move_selection(&mut self.ui, results.len(), 1),
            Keysym::Page_Up => panel::clipboard::move_selection(&mut self.ui, results.len(), -(panel::clipboard::ROWS as i32)),
            Keysym::Page_Down => panel::clipboard::move_selection(&mut self.ui, results.len(), panel::clipboard::ROWS as i32),
            Keysym::Home => panel::clipboard::move_selection(&mut self.ui, results.len(), -(results.len() as i32)),
            Keysym::End => panel::clipboard::move_selection(&mut self.ui, results.len(), results.len() as i32),
            Keysym::Return | Keysym::KP_Enter => {
                if let Some(&i) = results.get(self.ui.clip_selected) {
                    self.clip_pick(i);
                }
            }
            Keysym::Delete | Keysym::KP_Delete => {
                if let Some(&i) = results.get(self.ui.clip_selected) {
                    self.clip_delete(i);
                }
            }
            Keysym::BackSpace => {
                if self.ui.clip_query.pop().is_none() {
                    return true;
                }
                self.ui.clip_selected = 0;
                self.ui.clip_scroll = 0;
            }
            Keysym::Escape if !self.ui.clip_query.is_empty() => {
                self.ui.clip_query.clear();
                self.ui.clip_selected = 0;
                self.ui.clip_scroll = 0;
            }
            _ => {
                let Some(text) = event.utf8.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) else {
                    return false;
                };
                self.ui.clip_query.push_str(text);
                self.ui.clip_selected = 0;
                self.ui.clip_scroll = 0;
            }
        }
        true
    }

    /// Phím trong trang sửa: gõ, xoá, đi con trỏ; Enter lưu, Shift+Enter xuống dòng, Esc huỷ.
    fn clip_edit_key(&mut self, event: &smithay_client_toolkit::seat::keyboard::KeyEvent) -> bool {
        use smithay_client_toolkit::seat::keyboard::Keysym;
        let (shift, ctrl) = (self.mods.shift, self.mods.ctrl);
        match event.keysym {
            Keysym::Escape => {
                self.clip_back_to_list();
                return true;
            }
            Keysym::Return | Keysym::KP_Enter if !shift => {
                self.clip_save_edit();
                return true;
            }
            Keysym::s | Keysym::S if ctrl => {
                self.clip_save_edit();
                return true;
            }
            _ => {}
        }
        let scale = ui_kit::scale::buffer_scale(self.scale, self.viewport.is_some());
        let Some(ed) = self.ui.clip_edit.as_mut() else { return false };
        let rows = panel::clipboard::EDIT_ROWS as i32;
        let vertical = |ed: &mut Editor, delta: i32, fonts: &mut crate::ui::bar::Fonts| {
            let lines = panel::clipboard::edit_lines(&mut fonts.regular, scale, &ed.text);
            ed.vertical(&lines, delta);
        };
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter => ed.insert("\n"),
            Keysym::BackSpace => ed.backspace(),
            Keysym::Delete | Keysym::KP_Delete => ed.delete(),
            Keysym::Left | Keysym::KP_Left => ed.left(),
            Keysym::Right | Keysym::KP_Right => ed.right(),
            Keysym::Home | Keysym::KP_Home if ctrl => ed.cursor = 0,
            Keysym::End | Keysym::KP_End if ctrl => ed.cursor = ed.text.len(),
            Keysym::Home | Keysym::KP_Home => ed.home(),
            Keysym::End | Keysym::KP_End => ed.end(),
            Keysym::Up | Keysym::KP_Up => vertical(ed, -1, &mut self.fonts),
            Keysym::Down | Keysym::KP_Down => vertical(ed, 1, &mut self.fonts),
            Keysym::Page_Up => vertical(ed, -rows, &mut self.fonts),
            Keysym::Page_Down => vertical(ed, rows, &mut self.fonts),
            _ => {
                let Some(text) = event.utf8.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) else {
                    return true;
                };
                if !ctrl {
                    ed.insert(text);
                }
            }
        }
        true
    }
}

/// Dữ liệu của ext_data_control_manager_v1: không có sự kiện.
pub(super) struct ManagerData;

impl Dispatch2<ExtDataControlManagerV1, Bar> for ManagerData {
    fn event(&self, _: &mut Bar, _: &ExtDataControlManagerV1, _: <ExtDataControlManagerV1 as Proxy>::Event, _: &Connection, _: &QueueHandle<Bar>) {}
}

pub(super) struct DeviceData;

impl Dispatch2<ExtDataControlDeviceV1, Bar> for DeviceData {
    event_created_child!(Bar, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, OfferData::default())
    ]);

    fn event(&self, bar: &mut Bar, device: &ExtDataControlDeviceV1, event: ext_data_control_device_v1::Event, _: &Connection, _: &QueueHandle<Bar>) {
        use ext_data_control_device_v1::Event;
        match event {
            // Các kiểu dữ liệu tới ngay sau (sự kiện của chính offer), trước sự kiện selection.
            Event::DataOffer { .. } => {}
            Event::Selection { id } => bar.clip_selection(id),
            // Vùng chọn để dán bằng nút giữa chuột: không lưu.
            Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            Event::Finished => {
                device.destroy();
                if bar.clip.device.as_ref() == Some(device) {
                    bar.clip.device = None;
                }
            }
            _ => {}
        }
    }
}

/// Các kiểu dữ liệu (mime) app đưa ra cho một lần chép.
#[derive(Default)]
pub(super) struct OfferData {
    mimes: Mutex<Vec<String>>,
}

impl Dispatch2<ExtDataControlOfferV1, Bar> for OfferData {
    fn event(&self, _: &mut Bar, _: &ExtDataControlOfferV1, event: ext_data_control_offer_v1::Event, _: &Connection, _: &QueueHandle<Bar>) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            self.mimes.lock().expect("khoá kiểu dữ liệu").push(mime_type);
        }
    }
}

pub(super) struct SourceData;

impl Dispatch2<ExtDataControlSourceV1, Bar> for SourceData {
    fn event(&self, bar: &mut Bar, source: &ExtDataControlSourceV1, event: ext_data_control_source_v1::Event, _: &Connection, _: &QueueHandle<Bar>) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => bar.clip_send(source, mime_type, fd),
            ext_data_control_source_v1::Event::Cancelled => bar.clip_cancelled(source),
            _ => {}
        }
    }
}
