#![cfg(target_os = "linux")]
//! Chép ảnh của app lên GPU lúc dựng cảnh, và đo phần việc GPU của mỗi khung.
//!
//! App vẽ bằng CPU (Qt Widgets như Telegram, Konsole; wl_shm) gửi ảnh trong bộ nhớ thường, compositor
//! phải chép phần đã đổi lên GPU. Trước đây chép ngay mỗi lần app commit: app commit nhanh hơn màn hình
//! (Telegram mở chat có emoji động: ~90 lần/giây, rải đều trong chu kỳ) thì có lần chép không bao giờ
//! được hiện, và thời gian chép không nằm trong số liệu hay nhịp vẽ. Giờ commit chỉ đánh dấu bề mặt;
//! đầu lần vẽ chép một lần cho mọi commit từ lần vẽ trước (Smithay chép vùng đổi gộp từ lần chép trước,
//! `damage_since`), tính vào thời gian dựng cảnh để `domain::pacing` chừa đủ chỗ.
//!
//! Lúc GPU vẽ xong khung đọc từ fence của khung (sync_file): kernel ghi lại lúc fence xong, nên số đo
//! không lệch theo lúc vòng sự kiện rảnh để xử lý.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay::backend::renderer::Renderer;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::{CommitCounter, RendererSurfaceStateUserData, import_surface};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::compositor::{SurfaceData, TraversalAction, with_surface_tree_downward};
use smithay::wayland::shm::with_buffer_contents;

/// Lần commit có ảnh đã chép gần nhất của một bề mặt (để biết lần chép sau chép bao nhiêu).
#[derive(Default)]
struct Uploaded(Mutex<Option<CommitCounter>>);

/// Chép ảnh mới của `root` và các bề mặt con (nếu có), trả số byte ảnh wl_shm đã chép (ước lượng
/// theo vùng đổi; dmabuf của app vẽ bằng GPU không phải chép nên không tính).
pub(super) fn import_tree(renderer: &mut GlesRenderer, root: &WlSurface) -> u64 {
    let mut bytes = 0;
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| bytes += import_one(renderer, states),
        |_, _, _| true,
    );
    bytes
}

fn import_one(renderer: &mut GlesRenderer, states: &SurfaceData) -> u64 {
    let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else { return 0 };
    states.data_map.insert_if_missing_threadsafe(Uploaded::default);
    let Some(seen) = states.data_map.get::<Uploaded>() else { return 0 };
    let context = renderer.context_id();
    let mut seen = seen.0.lock().unwrap();
    let bytes = {
        let d = data.lock().unwrap();
        let Some(buffer) = d.buffer() else { return 0 };
        if d.texture::<GlesTexture>(context.clone()).is_some() {
            // Đã có ảnh của lần commit này (vẽ trước đó đã tự nhập): ghi nhận để lần sau tính đúng.
            *seen = Some(d.current_commit());
            return 0;
        }
        let damage = d.damage_since(*seen);
        with_buffer_contents(buffer, |_, _, b| {
            let full = b.width.max(0) as u64 * b.height.max(0) as u64;
            let area: u64 = damage.iter().map(|r| r.size.w.max(0) as u64 * r.size.h.max(0) as u64).sum();
            // Không có vùng đổi thì GLES chép cả ảnh.
            let px = if area == 0 { full } else { area.min(full) };
            px * (b.stride / b.width.max(1)).max(1) as u64
        })
        .unwrap_or(0)
    };
    // Lỗi (ảnh hỏng) thì Smithay tự ghi log; lúc dựng cảnh sẽ thử nhập lại.
    if import_surface(renderer, states).is_ok() {
        let d = data.lock().unwrap();
        if d.texture::<GlesTexture>(context).is_some() {
            *seen = Some(d.current_commit());
            return bytes;
        }
    }
    0
}

/// `struct sync_file_info` của `linux/sync_file.h`.
#[repr(C)]
#[derive(Default)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

/// `struct sync_fence_info` của `linux/sync_file.h`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SyncFenceInfo {
    obj_name: [u8; 32],
    driver_name: [u8; 32],
    status: i32,
    flags: u32,
    timestamp_ns: u64,
}

/// `_IOWR('>', 4, struct sync_file_info)`.
const SYNC_IOC_FILE_INFO: libc::c_ulong = 0xC038_3E04;

/// Lúc fence trong sync_file `fd` xong (kernel ghi theo CLOCK_MONOTONIC, đồng hồ của `Instant`);
/// không đọc được hay chưa xong thì `None`.
pub(super) fn signaled_at(fd: BorrowedFd<'_>) -> Option<Instant> {
    let mut info = SyncFileInfo::default();
    // Lần đầu (num_fences = 0): kernel chỉ trả số fence.
    // SAFETY: `info` đúng cấu trúc kernel đợi, sống tới hết lời gọi.
    if unsafe { libc::ioctl(fd.as_raw_fd(), SYNC_IOC_FILE_INFO as _, &mut info) } != 0 || info.num_fences == 0 {
        return None;
    }
    let mut fences = vec![SyncFenceInfo::default(); info.num_fences as usize];
    info = SyncFileInfo { num_fences: fences.len() as u32, sync_fence_info: fences.as_mut_ptr() as u64, ..Default::default() };
    // SAFETY: mảng `fences` đủ `num_fences` phần tử, sống tới hết lời gọi.
    if unsafe { libc::ioctl(fd.as_raw_fd(), SYNC_IOC_FILE_INFO as _, &mut info) } != 0 || info.status != 1 {
        return None;
    }
    let ts = fences.iter().map(|f| f.timestamp_ns).max().filter(|&t| t > 0)?;
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `now` là timespec hợp lệ.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return None;
    }
    let now_ns = now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64;
    Instant::now().checked_sub(Duration::from_nanos(now_ns.saturating_sub(ts)))
}
