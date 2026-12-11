#![cfg(target_os = "linux")]
//! Chép ảnh của app lên GPU lúc dựng cảnh, và đo phần việc GPU của mỗi khung.
//!
//! App vẽ bằng CPU (Qt Widgets như Telegram, Konsole; wl_shm) gửi ảnh trong bộ nhớ thường, compositor
//! phải chép phần đã đổi lên GPU. Trước đây chép ngay mỗi lần app commit: app commit nhanh hơn màn hình
//! (Telegram mở chat có emoji động: ~90 lần/giây, rải đều trong chu kỳ) thì có lần chép không bao giờ
//! được hiện, và thời gian chép không nằm trong số liệu hay nhịp vẽ. Giờ commit chỉ đánh dấu bề mặt;
//! đầu lần vẽ chép một lần cho mọi commit từ lần vẽ trước, tính vào thời gian dựng cảnh để
//! `domain::pacing` chừa đủ chỗ.
//!
//! Smithay gộp vùng đổi của các commit bằng cách nối danh sách (`DamageBag::damage_since`), và GLES chép
//! từng hình chữ nhật một: ba commit cùng đổi cả cửa sổ thành ba lần chép cả cửa sổ (đo trên HP: 22 ms
//! thay vì 7 ms). Nên lúc nhập, Smithay gọi qua [`Merged`]: bỏ hình nằm trong hình khác, và chép một
//! hình bao nếu tổng diện tích không nhỏ hơn nó ([`merge`]).
//!
//! Lúc GPU vẽ xong khung đọc từ fence của khung (sync_file): kernel ghi lại lúc fence xong, nên số đo
//! không lệch theo lúc vòng sự kiện rảnh để xử lý.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::allocator::{Format, Fourcc};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTarget, GlesTexture};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::utils::{CommitCounter, RendererSurfaceStateUserData, import_surface};
use smithay::backend::renderer::{
    ContextId, DebugFlags, ImportDma, ImportDmaWl, ImportMem, ImportMemWl, Renderer, RendererSuper, TextureFilter,
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform};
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
        let damage = merge(&d.damage_since(*seen));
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
    if import_surface(&mut Merged(renderer), states).is_ok() {
        let d = data.lock().unwrap();
        if d.texture::<GlesTexture>(context).is_some() {
            *seen = Some(d.current_commit());
            return bytes;
        }
    }
    0
}

/// Vùng đổi gộp của nhiều commit, bỏ phần chép lặp: hình nằm trọn trong hình khác (emoji động, hàng
/// đang rê chuột, cả cửa sổ lặp lại mỗi commit) bị bỏ; còn lại mà tổng diện tích không nhỏ hơn hình bao
/// thì chép một hình bao. Danh sách rỗng giữ nguyên (GLES hiểu là chép cả ảnh).
pub(super) fn merge(damage: &[Rectangle<i32, BufferCoord>]) -> Vec<Rectangle<i32, BufferCoord>> {
    let rects: Vec<_> = damage.iter().copied().filter(|r| !r.is_empty()).collect();
    let mut kept: Vec<Rectangle<i32, BufferCoord>> = Vec::with_capacity(rects.len());
    for (i, r) in rects.iter().enumerate() {
        // Nằm trong hình khác; hai hình y hệt thì giữ hình đầu.
        let inside = rects.iter().enumerate().any(|(j, o)| j != i && o.contains_rect(*r) && (o != r || j < i));
        if !inside {
            kept.push(*r);
        }
    }
    let Some(bbox) = kept.iter().copied().reduce(|a, b| a.merge(b)) else { return kept };
    let area = |r: &Rectangle<i32, BufferCoord>| r.size.w as i64 * r.size.h as i64;
    if kept.len() > 1 && kept.iter().map(area).sum::<i64>() >= area(&bbox) { vec![bbox] } else { kept }
}

/// GlesRenderer cho riêng lúc nhập ảnh: như cũ, chỉ hợp nhất vùng đổi trước khi chép ảnh wl_shm.
/// Cùng ContextId với renderer thật, nên ảnh đã nhập dùng luôn được lúc dựng cảnh.
#[derive(Debug)]
struct Merged<'a>(&'a mut GlesRenderer);

impl RendererSuper for Merged<'_> {
    type Error = GlesError;
    type TextureId = GlesTexture;
    type Framebuffer<'buffer> = GlesTarget<'buffer>;
    type Frame<'frame, 'buffer>
        = GlesFrame<'frame, 'buffer>
    where
        'buffer: 'frame,
        Self: 'frame;
}

impl Renderer for Merged<'_> {
    fn context_id(&self) -> ContextId<GlesTexture> {
        self.0.context_id()
    }
    fn downscale_filter(&mut self, filter: TextureFilter) -> Result<(), GlesError> {
        self.0.downscale_filter(filter)
    }
    fn upscale_filter(&mut self, filter: TextureFilter) -> Result<(), GlesError> {
        self.0.upscale_filter(filter)
    }
    fn set_debug_flags(&mut self, flags: DebugFlags) {
        self.0.set_debug_flags(flags)
    }
    fn debug_flags(&self) -> DebugFlags {
        self.0.debug_flags()
    }
    fn render<'frame, 'buffer>(
        &'frame mut self,
        framebuffer: &'frame mut GlesTarget<'buffer>,
        output_size: Size<i32, Physical>,
        dst_transform: Transform,
    ) -> Result<GlesFrame<'frame, 'buffer>, GlesError>
    where
        'buffer: 'frame,
    {
        self.0.render(framebuffer, output_size, dst_transform)
    }
    fn wait(&mut self, sync: &SyncPoint) -> Result<(), GlesError> {
        self.0.wait(sync)
    }
    fn cleanup_texture_cache(&mut self) -> Result<(), GlesError> {
        self.0.cleanup_texture_cache()
    }
}

impl ImportMem for Merged<'_> {
    fn import_memory(&mut self, data: &[u8], format: Fourcc, size: Size<i32, BufferCoord>, flipped: bool) -> Result<GlesTexture, GlesError> {
        self.0.import_memory(data, format, size, flipped)
    }
    fn update_memory(&mut self, texture: &GlesTexture, data: &[u8], region: Rectangle<i32, BufferCoord>) -> Result<(), GlesError> {
        self.0.update_memory(texture, data, region)
    }
    fn mem_formats(&self) -> Box<dyn Iterator<Item = Fourcc>> {
        self.0.mem_formats()
    }
}

impl ImportMemWl for Merged<'_> {
    fn import_shm_buffer(
        &mut self,
        buffer: &WlBuffer,
        surface: Option<&SurfaceData>,
        damage: &[Rectangle<i32, BufferCoord>],
    ) -> Result<GlesTexture, GlesError> {
        self.0.import_shm_buffer(buffer, surface, &merge(damage))
    }
    fn shm_formats(&self) -> Box<dyn Iterator<Item = wl_shm::Format>> {
        self.0.shm_formats()
    }
}

impl ImportDma for Merged<'_> {
    fn dmabuf_formats(&self) -> FormatSet {
        self.0.dmabuf_formats()
    }
    fn has_dmabuf_format(&self, format: Format) -> bool {
        self.0.has_dmabuf_format(format)
    }
    fn import_dmabuf(&mut self, dmabuf: &Dmabuf, damage: Option<&[Rectangle<i32, BufferCoord>]>) -> Result<GlesTexture, GlesError> {
        self.0.import_dmabuf(dmabuf, damage)
    }
}

impl ImportDmaWl for Merged<'_> {}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, BufferCoord> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn repeated_damage_is_uploaded_once() {
        let full = r(0, 0, 2732, 1468);
        // Ba commit cùng đổi cả cửa sổ: một lần chép.
        assert_eq!(merge(&[full, full, full]), vec![full]);
        // Emoji động: cùng bốn ô mỗi commit.
        let emoji: Vec<_> = (0..4).map(|i| r(40 + i * 80, 40, 48, 48)).collect();
        let twice: Vec<_> = emoji.iter().chain(&emoji).copied().collect();
        assert_eq!(merge(&twice), emoji, "ô rời nhau giữ riêng, không chép cả hình bao");
        // Hàng đang rê chuột nằm trong lần vẽ lại cả cửa sổ.
        assert_eq!(merge(&[r(0, 700, 2732, 64), full]), vec![full]);
        // Hai hàng chồng nhau nhiều: một hình bao.
        assert_eq!(merge(&[r(0, 0, 100, 60), r(0, 20, 100, 60)]), vec![r(0, 0, 100, 80)]);
        assert_eq!(merge(&[]), vec![], "rỗng giữ nguyên");
    }
}
