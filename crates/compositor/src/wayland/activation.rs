#![cfg(target_os = "linux")]
//! xdg-activation: app xin đưa cửa sổ của nó ra trước (luật đồng ý ở `state::launch`).

use smithay::delegate_xdg_activation;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData};

use crate::state::Comp;

impl XdgActivationHandler for Comp {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let allowed = self.activation_allowed(&data);
        self.xdg_activation_state.remove_token(&token);
        if let Some(id) = self.desks.id_of(&surface).filter(|_| allowed) {
            self.activate_window(id);
        }
    }
}

delegate_xdg_activation!(Comp);
