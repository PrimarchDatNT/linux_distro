//! Lịch sử clipboard trên Wayland: thanh bar là một trình quản lý clipboard (như Klipper) qua giao
//! thức ext-data-control của compositor.
//!
//! - Clipboard đổi (app chép): đọc nội dung qua pipe ở luồng riêng (`services::clipboard`), thêm
//!   vào lịch sử (`model::clipboard`), lưu xuống đĩa.
//! - Clipboard trống (app vừa chép đã đóng, hay mới đăng nhập): bar đặt lại mục mới nhất, nên vẫn
//!   dán được (Klipper cũng làm vậy).
//! - Chọn một mục trong lịch sử: bar giữ nội dung đó trong clipboard, app dán thì bar gửi qua pipe.
//! - Chỉ đọc clipboard thường (Ctrl+C), không đọc vùng chọn để dán bằng nút giữa chuột.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use smithay_client_toolkit::reexports::client::globals::GlobalList;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle, event_created_child};
use smithay_client_toolkit::reexports::protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

use crate::model::clipboard::{self as model, Content, Entry, History, IMAGE_MIME, Want};
use crate::services::clipboard::{self as io, Store};
use crate::ui::panel::{self, Page};

use super::Bar;

/// Không đặt lại clipboard trống quá một lần trong chừng này (phòng vòng lặp với app lạ).
const RESTORE_GAP: Duration = Duration::from_secs(1);

/// Việc từ các luồng của clipboard gửi về vòng lặp sự kiện.
pub(super) enum ClipEvent {
    /// Lịch sử đã lưu đọc xong.
    Loaded(Vec<Entry>),
    /// Đọc xong nội dung lần đổi clipboard thứ `generation`.
    Read { generation: u64, entry: Option<Entry> },
}

pub(super) struct Clip {
    manager: Option<ExtDataControlManagerV1>,
    device: Option<ExtDataControlDeviceV1>,
    /// Nội dung bar đang giữ trong clipboard.
    source: Option<(ExtDataControlSourceV1, Content)>,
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
        Self {
            manager,
            device: None,
            source: None,
            history: History::default(),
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
                // Mục chép trong lúc đang đọc đứng trước mục đã lưu.
                let fresh = std::mem::take(&mut self.clip.history.items);
                self.clip.history.items = items;
                for e in fresh.into_iter().rev() {
                    self.clip.history.push(e);
                }
                self.clip.loaded = true;
                self.clip.save();
                self.clip_restore();
            }
            ClipEvent::Read { generation, entry } => {
                if generation != self.clip.generation {
                    return;
                }
                let Some(entry) = entry else { return };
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
        if let Some(want) = model::pick(&mimes) {
            let mime = match want {
                Want::Text(m) => m,
                Want::Image => IMAGE_MIME,
            };
            match std::io::pipe() {
                Ok((reader, writer)) => {
                    offer.receive(mime.to_string(), writer.as_fd());
                    drop(writer);
                    let (generation, tx) = (self.clip.generation, self.clip.tx.clone());
                    let reader = OwnedFd::from(reader);
                    let spawned = std::thread::Builder::new().name("clipboard-read".into()).spawn(move || {
                        let entry = io::read_all(reader, io::limit_for(&want)).and_then(|bytes| io::entry_from(&want, bytes));
                        let _ = tx.send(ClipEvent::Read { generation, entry });
                    });
                    if let Err(e) = spawned {
                        eprintln!("Không mở được luồng đọc clipboard: {e}");
                    }
                }
                Err(e) => eprintln!("Không tạo được pipe để đọc clipboard: {e}"),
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
        let Some(content) = self.clip.history.items.first().map(|e| e.content.clone()) else { return };
        self.clip.last_restore = Some(Instant::now());
        self.clip_offer(content);
    }

    /// Bar giữ `content` trong clipboard.
    fn clip_offer(&mut self, content: Content) {
        let (Some(manager), Some(device)) = (&self.clip.manager, &self.clip.device) else { return };
        let source = manager.create_data_source(&self.qh, SourceData);
        for mime in content.mimes() {
            source.offer(mime.to_string());
        }
        device.set_selection(Some(&source));
        if let Some((old, _)) = self.clip.source.replace((source, content)) {
            old.destroy();
        }
        self.clip.empty = false;
    }

    /// App hỏi nội dung bar đang giữ, kiểu `mime`: ghi vào pipe ở luồng riêng.
    fn clip_send(&mut self, source: &ExtDataControlSourceV1, mime: String, fd: OwnedFd) {
        let data = self.clip.source.as_ref().filter(|(s, _)| s == source).and_then(|(_, c)| c.bytes_for(&mime));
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
        let Some(content) = self.clip.history.items.get(i).map(|e| e.content.clone()) else { return };
        self.clip.history.promote(i);
        self.clip.save();
        self.clip_offer(content);
        self.close_panel();
    }

    /// Xoá mục `i` khỏi lịch sử (không đổi clipboard đang có).
    pub(super) fn clip_delete(&mut self, i: usize) {
        self.clip.history.remove(i);
        self.clip.save();
        let len = self.clip.history.filter(&self.ui.clip_query).len();
        panel::clipboard::move_selection(&mut self.ui, len, 0);
        panel::clipboard::scroll(&mut self.ui, len, 0);
    }

    /// Xoá hết lịch sử, và cả clipboard nếu nội dung đang là của bar.
    pub(super) fn clip_clear(&mut self) {
        self.clip.history = History::default();
        self.clip.save();
        if let Some((source, _)) = self.clip.source.take() {
            if let Some(device) = &self.clip.device {
                device.set_selection(None);
            }
            source.destroy();
        }
        self.ui.clip_selected = 0;
        self.ui.clip_scroll = 0;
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
    }

    /// Phím trên trang Clipboard; `true` nếu đã dùng phím đó.
    pub(super) fn clip_key(&mut self, event: &smithay_client_toolkit::seat::keyboard::KeyEvent) -> bool {
        use smithay_client_toolkit::seat::keyboard::Keysym;
        let results = self.clip.history.filter(&self.ui.clip_query);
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
