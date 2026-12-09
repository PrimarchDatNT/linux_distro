#![cfg(target_os = "linux")]
//! wl_seat (bàn phím, chuột của app), clipboard và kéo thả (data-device), vùng chọn để dán bằng nút
//! giữa chuột (primary selection), và data-control cho trình quản lý clipboard (lịch sử clipboard của
//! thanh bar; wl-copy, wl-paste, cliphist…).

use smithay::desktop::layer_map_for_output;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler, set_data_device_focus,
};
use smithay::wayland::selection::ext_data_control::{DataControlHandler as ExtDataControlHandler, DataControlState as ExtDataControlState};
use smithay::wayland::selection::primary_selection::{PrimarySelectionHandler, PrimarySelectionState, set_primary_focus};
use smithay::wayland::selection::wlr_data_control::{DataControlHandler as WlrDataControlHandler, DataControlState as WlrDataControlState};
use smithay::{
    delegate_data_control, delegate_data_device, delegate_ext_data_control, delegate_primary_selection, delegate_seat,
};

use crate::render::cursor::DndIcon;
use crate::state::Comp;
use crate::state::outputs::send_scale;
use crate::wayland::compositor::take_buffer_delta;

// ----- wl_seat, clipboard, output -----

impl SeatHandler for Comp {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Comp> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: smithay::input::pointer::CursorImageStatus) {
        self.cursor_status = image;
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
    }
}

delegate_seat!(Comp);

impl SelectionHandler for Comp {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Comp {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Comp {
    /// Giữ icon app gửi kèm để vẽ theo con trỏ, và báo tỉ lệ màn hình cho app vẽ icon đủ nét.
    fn started(&mut self, _source: Option<WlDataSource>, icon: Option<WlSurface>, _seat: Seat<Self>) {
        self.dnd_icon = icon.map(|surface| {
            if let Some(output) = self.main_output() {
                send_scale(&surface, &output);
            }
            // App có thể đã dời ảnh trước khi bắt đầu kéo (để đầu con trỏ nằm giữa icon).
            let offset = take_buffer_delta(&surface);
            DndIcon { surface, offset }
        });
        self.queue_redraw();
    }

    /// Thả xong hoặc huỷ: bỏ icon.
    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.dnd_icon = None;
        self.queue_redraw();
    }
}
impl ServerDndGrabHandler for Comp {}

delegate_data_device!(Comp);

impl PrimarySelectionHandler for Comp {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.selection.primary
    }
}

delegate_primary_selection!(Comp);

impl ExtDataControlHandler for Comp {
    fn data_control_state(&self) -> &ExtDataControlState {
        &self.selection.ext_control
    }
}

delegate_ext_data_control!(Comp);

impl WlrDataControlHandler for Comp {
    fn data_control_state(&self) -> &WlrDataControlState {
        &self.selection.wlr_control
    }
}

delegate_data_control!(Comp);

impl Comp {
    /// Có app vừa thoát: nếu nó đang giữ clipboard (hay vùng chọn nút giữa chuột) thì báo cho mọi
    /// app và trình quản lý clipboard là đã trống. Smithay chỉ kiểm tra lúc gửi lại vùng chọn, tức là
    /// khi focus đổi; app chép không có cửa sổ (wl-copy) thoát, hay không cửa sổ nào đang được chọn,
    /// thì không ai biết. Ép gửi lại bằng cách đổi focus đi rồi đặt lại: sang "không ai", hoặc khi đã
    /// là "không ai" thì sang thanh bar (bar không có wl_data_device nên không nhận gì).
    pub fn refresh_selection(&mut self) {
        let dh = self.display_handle.clone();
        let seat = self.seat.clone();
        let focus = seat.get_keyboard().and_then(|k| k.current_focus()).and_then(|s| dh.get_client(s.id()).ok());
        let detour = match &focus {
            Some(_) => None,
            None => {
                let surfaces: Vec<WlSurface> = self
                    .space
                    .outputs()
                    .flat_map(|o| layer_map_for_output(o).layers().map(|l| l.wl_surface().clone()).collect::<Vec<_>>())
                    .collect();
                match surfaces.iter().find_map(|s| dh.get_client(s.id()).ok()) {
                    Some(c) => Some(c),
                    None => return,
                }
            }
        };
        set_data_device_focus(&dh, &seat, detour.clone());
        set_data_device_focus(&dh, &seat, focus.clone());
        set_primary_focus(&dh, &seat, detour);
        set_primary_focus(&dh, &seat, focus);
    }
}

/// Các global về vùng chọn ngoài data-device: giữ để sống suốt phiên.
pub struct Selection {
    pub primary: PrimarySelectionState,
    /// ext-data-control (chuẩn mới) và wlr-data-control (công cụ cũ hơn): cho trình quản lý clipboard
    /// đọc và đặt clipboard. App nào cũng dùng được, như sway, niri, KDE.
    pub ext_control: ExtDataControlState,
    pub wlr_control: WlrDataControlState,
}

impl Selection {
    pub fn new(dh: &smithay::reexports::wayland_server::DisplayHandle) -> Self {
        let primary = PrimarySelectionState::new::<Comp>(dh);
        let ext_control = ExtDataControlState::new::<Comp, _>(dh, Some(&primary), |_| true);
        let wlr_control = WlrDataControlState::new::<Comp, _>(dh, Some(&primary), |_| true);
        Self { primary, ext_control, wlr_control }
    }
}
