//! Phần Wayland (smithay-client-toolkit) dùng chung cho các client của distro: thanh bar và màn khoá.
//! Chỉ có khi bật tính năng `wayland` (chỉ trên Linux).
//!
//! - Dữ liệu cho các đối tượng viewporter / fractional-scale (sctk không có sẵn): [`NoEvents`] cho
//!   đối tượng không có sự kiện cần xử lý, [`OnScale`] gọi lại khi compositor báo tỉ lệ mới.
//! - Bộ đệm SHM từ ảnh vẽ bằng CPU, và đặt tỉ lệ cho bề mặt (viewport hoặc tỉ lệ nguyên).
//!
//! Client dùng các kiểu này phải gọi `smithay_client_toolkit::delegate_dispatch2!(KiểuTrạngThái)`.

use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::reexports::client::protocol::{wl_shm, wl_surface::WlSurface};
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use textrender::Canvas;

/// Dữ liệu của viewporter, viewport và fractional-scale manager: không có sự kiện nào cần xử lý.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoEvents;

impl<D> Dispatch2<WpViewporter, D> for NoEvents {
    fn event(&self, _: &mut D, _: &WpViewporter, _: <WpViewporter as Proxy>::Event, _: &Connection, _: &QueueHandle<D>) {}
}

impl<D> Dispatch2<WpViewport, D> for NoEvents {
    fn event(&self, _: &mut D, _: &WpViewport, _: <WpViewport as Proxy>::Event, _: &Connection, _: &QueueHandle<D>) {}
}

impl<D> Dispatch2<WpFractionalScaleManagerV1, D> for NoEvents {
    fn event(
        &self,
        _: &mut D,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<D>,
    ) {
    }
}

/// Dữ liệu của một `wp_fractional_scale_v1`: compositor báo tỉ lệ ưa thích (đơn vị 1/120) thì gọi
/// hàm này với tỉ lệ thật (1.25, 1.5…).
pub struct OnScale<D>(pub fn(&mut D, &WpFractionalScaleV1, f32));

impl<D> Clone for OnScale<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for OnScale<D> {}

impl<D> Dispatch2<WpFractionalScaleV1, D> for OnScale<D> {
    fn event(&self, state: &mut D, proxy: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &Connection, _: &QueueHandle<D>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            (self.0)(state, proxy, scale as f32 / 120.0);
        }
    }
}

/// Bộ đệm Xrgb8888 chứa ảnh `canvas`. Hết bộ nhớ thì báo ra log và trả về `None`.
pub fn opaque_buffer(pool: &mut SlotPool, canvas: &Canvas) -> Option<Buffer> {
    let (w, h) = (canvas.width as i32, canvas.height as i32);
    let Ok((buffer, data)) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888) else {
        eprintln!("Không cấp được bộ nhớ cho ảnh {w}×{h}");
        return None;
    };
    crate::pixels::write_bgrx(canvas, data);
    Some(buffer)
}

/// Bộ đệm Argb8888 cỡ `w` × `h` chứa ảnh BGRA đã nhân độ trong suốt `argb`.
pub fn argb_buffer(pool: &mut SlotPool, argb: &[u8], w: i32, h: i32) -> Option<Buffer> {
    let (buffer, data) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888).ok()?;
    // SlotPool làm tròn vùng nhớ lên bội số 64 byte: chỉ chép đúng phần của ảnh.
    data[..argb.len()].copy_from_slice(argb);
    Some(buffer)
}

/// Cho compositor biết ảnh sắp gắn vào `surface` vẽ ở tỉ lệ `scale`: có viewport thì ảnh co về
/// đúng cỡ logic `logical`, không thì báo tỉ lệ nguyên.
pub fn set_scale(surface: &WlSurface, viewport: Option<&WpViewport>, logical: (i32, i32), scale: f32) {
    match viewport {
        Some(vp) => {
            surface.set_buffer_scale(1);
            vp.set_destination(logical.0, logical.1);
        }
        None => surface.set_buffer_scale(scale as i32),
    }
}
