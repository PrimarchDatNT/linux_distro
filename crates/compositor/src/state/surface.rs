#![cfg(target_os = "linux")]
//! Đọc thông tin của bề mặt / cửa sổ của app: app_id, tên, bề mặt gốc, tiến trình.

use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{DisplayHandle, Resource};
use smithay::wayland::compositor::{get_parent, with_states};
use smithay::wayland::shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData};

/// app_id của cửa sổ (rỗng nếu app chưa đặt).
pub fn toplevel_app_id(toplevel: &ToplevelSurface) -> String {
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| d.lock().expect("khoá dữ liệu toplevel").app_id.clone())
            .unwrap_or_default()
    })
}

/// Bề mặt gốc chứa `surface` (bề mặt con của cửa sổ hay của thanh bar → bề mặt cửa sổ / lớp đó).
pub fn root_surface(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

/// Tiến trình của app sở hữu bề mặt `surface` (`None` nếu không hỏi được, ví dụ app X11).
pub fn client_pid(surface: &WlSurface, dh: &DisplayHandle) -> Option<u32> {
    surface.client().and_then(|c| c.get_credentials(dh).ok()).map(|c| c.pid as u32)
}

/// Tên cửa sổ (tiêu đề), không có thì app_id.
pub fn title_or_app_id(window: &Window) -> String {
    let Some(toplevel) = window.toplevel() else { return String::new() };
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|d| {
                let d = d.lock().expect("khoá dữ liệu toplevel");
                d.title.clone().filter(|t| !t.is_empty()).or_else(|| d.app_id.clone()).unwrap_or_default()
            })
            .unwrap_or_default()
    })
}
