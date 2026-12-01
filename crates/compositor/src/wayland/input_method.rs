#![cfg(target_os = "linux")]
//! Gõ tiếng Việt: text-input (ô nhập chữ của app), input-method (bộ gõ như fcitx5),
//! virtual-keyboard (bộ gõ gửi phím).

use smithay::desktop::PopupKind;
use smithay::desktop::PopupManager;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::input_method::{InputMethodHandler, PopupSurface as ImePopupSurface};
use smithay::{
    delegate_input_method_manager, delegate_text_input_manager,
    delegate_virtual_keyboard_manager,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::state::Comp;

// ----- gõ tiếng Việt: text-input (app) và input-method (bộ gõ như fcitx5) -----

impl InputMethodHandler for Comp {
    fn new_popup(&mut self, surface: ImePopupSurface) {
        if let Err(e) = self.popups.track_popup(PopupKind::from(surface)) {
            eprintln!("Không hiện được cửa sổ gợi ý của bộ gõ: {e}");
        }
    }

    fn popup_repositioned(&mut self, _surface: ImePopupSurface) {}

    fn dismiss_popup(&mut self, surface: ImePopupSurface) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.desks
            .id_of(parent)
            .and_then(|id| self.desks.window(id))
            .and_then(|w| self.space.element_geometry(w))
            .unwrap_or_default()
    }
}

delegate_input_method_manager!(Comp);
delegate_text_input_manager!(Comp);
delegate_virtual_keyboard_manager!(Comp);
