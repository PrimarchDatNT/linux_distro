#![cfg(target_os = "linux")]
//! xdg-foreign: app đưa cửa sổ của nó cho app khác làm cửa sổ cha. Hộp chọn tệp của portal (KDE,
//! GTK) mở cho Brave, Slack… là cửa sổ của app khác; nhờ giao thức này nó biết cửa sổ cha và nổi
//! giữa cửa sổ đó như một hộp thoại (xem `wayland::xdg_shell`), không thành một tab hay ô riêng.

use smithay::delegate_xdg_foreign;
use smithay::wayland::xdg_foreign::{XdgForeignHandler, XdgForeignState};

use crate::state::Comp;

impl XdgForeignHandler for Comp {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

delegate_xdg_foreign!(Comp);
