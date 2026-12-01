#![cfg(target_os = "linux")]
//! Backend phần cứng: compositor chạy thẳng trên màn hình (DRM/KMS) và bàn phím, chuột thật
//! (libinput), qua phiên đăng nhập (libseat). Bản gọn của udev.rs trong anvil (Smithay 0.7):
//! chỉ dùng GPU chính, vẽ bằng OpenGL ES, chưa hỗ trợ cắm/rút GPU hay cho mượn màn hình.
//!
//! Phiên được mở trên một VT chưa hiện (ví dụ khởi động bằng systemd rồi mới chuyển VT) thì chưa
//! được điều khiển màn hình: compositor chờ tới khi logind báo tới lượt rồi mới mở GPU.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::compositor::{FrameFlags, PrimaryPlaneElement};
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode};
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::{Bind, ExportMem, ImportDma, ImportMemWl, Offscreen};
use smithay::backend::session::libseat::{LibSeatSession, LibSeatSessionNotifier};
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu};
use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
use smithay::output::{Mode as WlMode, Output, PhysicalProperties, Scale as OutputScale};
use smithay::reexports::calloop::{Dispatcher, EventLoop, RegistrationToken};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::{ModeFlags, ModeTypeFlags, connector, crtc};
use smithay::reexports::input::Libinput;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::utils::{Buffer as BufferCoord, DeviceFd, IsAlive, Logical, Point, Rectangle, Scale, Size, Transform};
use smithay::wayland::compositor::with_states;
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState};
use smithay::backend::drm::{DrmEventMetadata, DrmEventTime};
use smithay::backend::renderer::element::{RenderElementStates, default_primary_scanout_output_compare};
use smithay::desktop::utils::{
    OutputPresentationFeedback, surface_presentation_feedback_flags_from_states, surface_primary_scanout_output,
    update_surface_primary_scanout_output,
};
use smithay::desktop::{Space, Window, layer_map_for_output};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Clock, Monotonic};
use smithay::wayland::compositor::SurfaceData;
use smithay::wayland::presentation::{PresentationState, Refresh};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use crate::LoopData;
use crate::config::{ModeChoice, ModeInfo, guess_scale, pick_mode};
use crate::cursor::Cursor;
use crate::render::{CLEAR, OutputElement, scene_elements};
use crate::state::{Comp, CursorShape};

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
/// Đi kèm mỗi khung hình đưa lên màn hình: báo app khung của nó đã hiện lúc nào (presentation-time).
type Feedback = Option<OutputPresentationFeedback>;

/// Một màn hình đang chạy.
struct Screen {
    output: Output,
    global: GlobalId,
    drm: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>,
    /// Đã đưa một khung hình lên, đang chờ màn hình làm mới (vblank).
    frame_pending: bool,
    /// Khung hình đang chờ vblank là khung đã che kín (lúc đang khoá): hiện xong thì báo cho khoá.
    lock_frame_pending: bool,
    /// Có thay đổi chưa vẽ (xem `Comp::queue_redraw`).
    dirty: bool,
    /// Lần vẽ đã hẹn: ngay, sau vblank, hoặc sau một chu kỳ làm mới khi lần vẽ trước không có gì đổi.
    scheduled: Option<RegistrationToken>,
    /// Lần màn hình hiện khung gần nhất, và khung đang chờ hiện (số liệu, stats.rs).
    last_vblank: Option<Instant>,
    pending_stat: Option<crate::stats::Pending>,
}

impl Screen {
    fn new(output: Output, global: GlobalId, drm: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>) -> Self {
        Self {
            output,
            global,
            drm,
            frame_pending: false,
            lock_frame_pending: false,
            dirty: true,
            scheduled: None,
            last_vblank: None,
            pending_stat: None,
        }
    }

    /// Một chu kỳ làm mới của màn hình.
    fn frame_time(&self) -> Duration {
        let refresh = self.output.current_mode().map_or(60_000, |m| m.refresh.max(1));
        Duration::from_secs_f64(1000.0 / refresh as f64)
    }
}

/// Vẽ `elements` vào một ảnh ẩn `w×h` pixel thật rồi đọc điểm ảnh ra: mỗi điểm ảnh 4 byte R, G,
/// B, A, dòng trên cùng trước.
///
/// Không đảo dòng: Smithay vẽ vào texture theo chiều của ảnh (dòng trên cùng ở đầu bộ nhớ), nên
/// `glReadPixels` trả về đúng thứ tự. `TextureMapping::flipped()` của GLES luôn là `true` (đúng khi
/// đọc thẳng từ màn hình), không dùng được ở đây; test `offscreen_readback_is_upright` kiểm tra.
pub fn render_to_pixels(
    renderer: &mut GlesRenderer,
    elements: &[OutputElement],
    (w, h): (i32, i32),
    scale: Scale<f64>,
) -> Result<Vec<u8>, String> {
    let size = Size::<i32, BufferCoord>::from((w, h));
    let err = |what: &str, e: &dyn std::fmt::Debug| format!("{what}: {e:?}");
    let mut texture: GlesTexture =
        renderer.create_buffer(Fourcc::Abgr8888, size).map_err(|e| err("không tạo được ảnh ẩn", &e))?;
    let mut target = renderer.bind(&mut texture).map_err(|e| err("không vẽ được vào ảnh ẩn", &e))?;
    let mut tracker = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    tracker.render_output(renderer, &mut target, 0, elements, CLEAR).map_err(|e| err("không vẽ được cảnh", &e))?;
    let mapping = renderer
        .copy_framebuffer(&target, Rectangle::from_size(size), Fourcc::Abgr8888)
        .map_err(|e| err("không đọc được điểm ảnh", &e))?;
    let data = renderer.map_texture(&mapping).map_err(|e| err("không đọc được điểm ảnh", &e))?;
    let len = w as usize * 4 * h as usize;
    if data.len() < len {
        return Err(format!("ảnh đọc ra thiếu dữ liệu ({} byte, cần {len})", data.len()));
    }
    Ok(data[..len].to_vec())
}

/// Thời điểm hiện tại theo đồng hồ monotonic (khi DRM không báo mốc thời gian phần cứng).
fn monotonic_now() -> Duration {
    Clock::<Monotonic>::new().now().into()
}

/// Gom yêu cầu presentation-time của các cửa sổ và bề mặt layer-shell có hình trong khung sắp
/// đưa lên `output` (ghi lại màn hình chính của từng bề mặt trước, theo kết quả vẽ `states`).
fn presentation_feedback(space: &Space<Window>, output: &Output, states: &RenderElementStates) -> OutputPresentationFeedback {
    let mut feedback = OutputPresentationFeedback::new(output);
    let flags = |surface: &WlSurface, _: &SurfaceData| surface_presentation_feedback_flags_from_states(surface, states);
    let update = |surface: &WlSurface, data: &SurfaceData| {
        update_surface_primary_scanout_output(surface, output, data, states, default_primary_scanout_output_compare);
    };
    for window in space.elements() {
        window.with_surfaces(update);
        window.take_presentation_feedback(&mut feedback, surface_primary_scanout_output, flags);
    }
    let layers = layer_map_for_output(output);
    for layer in layers.layers() {
        layer.with_surfaces(update);
        layer.take_presentation_feedback(&mut feedback, surface_primary_scanout_output, flags);
    }
    feedback
}

/// Con trỏ cần vẽ: hình app đặt (hoặc ẩn), hình theo việc đang làm, và vị trí.
struct PointerLook<'a> {
    status: &'a CursorImageStatus,
    shape: CursorShape,
    pos: Point<f64, Logical>,
}

/// Phần tử vẽ con trỏ trên màn hình `output` (rỗng nếu con trỏ không nằm trên màn hình này).
fn cursor_elements(
    renderer: &mut GlesRenderer,
    cursor: &Cursor,
    cursor_buffers: &mut HashMap<(CursorShape, u32), MemoryRenderBuffer>,
    pointer: &PointerLook<'_>,
    output: &Output,
    out_geo: Rectangle<i32, Logical>,
) -> Vec<OutputElement> {
    let mut elements = Vec::new();
    if !out_geo.to_f64().contains(pointer.pos) {
        return elements;
    }
    let scale = Scale::from(output.current_scale().fractional_scale());
    let pos = pointer.pos - out_geo.loc.to_f64();
    match pointer.status {
        CursorImageStatus::Hidden => {}
        CursorImageStatus::Surface(surface) if surface.alive() => {
            let hotspot = with_states(surface, |states| {
                states
                    .data_map
                    .get::<Mutex<CursorImageAttributes>>()
                    .map(|a| a.lock().expect("khoá dữ liệu con trỏ").hotspot)
                    .unwrap_or_default()
            });
            let at = (pos - hotspot.to_f64()).to_physical(scale).to_i32_round();
            let surface_elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(renderer, surface, at, scale, 1.0, Kind::Cursor);
            elements.extend(surface_elements.into_iter().map(OutputElement::Surface));
        }
        _ => {
            // Hình theo việc đang làm (co giãn, di chuyển…), ảnh ở tỉ lệ nguyên gần nhất (đủ
            // nét), vẽ ra đúng cỡ logic của con trỏ.
            let shape = pointer.shape;
            let int_scale = output.current_scale().integer_scale().max(1) as u32;
            let image = cursor.image(shape, int_scale);
            let per_px = cursor.size() as f64 / image.size.max(1) as f64;
            let buffer = cursor_buffers.entry((shape, int_scale)).or_insert_with(|| {
                MemoryRenderBuffer::from_slice(
                    &image.pixels_rgba,
                    Fourcc::Argb8888,
                    (image.width as i32, image.height as i32),
                    1,
                    Transform::Normal,
                    None,
                )
            });
            let src = Rectangle::<f64, Logical>::from_size((image.width as f64, image.height as f64).into());
            let size: Size<i32, Logical> =
                ((image.width as f64 * per_px).round() as i32, (image.height as f64 * per_px).round() as i32).into();
            let hotspot = Point::<f64, Logical>::from((image.xhot as f64 * per_px, image.yhot as f64 * per_px));
            let at = (pos - hotspot).to_physical(scale);
            match MemoryRenderBufferRenderElement::from_buffer(renderer, at, buffer, None, Some(src), Some(size), Kind::Cursor) {
                Ok(el) => elements.push(OutputElement::Memory(el)),
                Err(e) => eprintln!("Không vẽ được con trỏ: {e:?}"),
            }
        }
    }
    elements
}

pub struct UdevData {
    pub session: LibSeatSession,
    renderer: GlesRenderer,
    manager: DrmOutputManager<Allocator, Exporter, Feedback, DrmDeviceFd>,
    scanner: DrmScanner,
    screens: HashMap<crtc::Handle, Screen>,
    cursor: Cursor,
    /// Ảnh con trỏ đã nạp lên GPU, theo hình và tỉ lệ nguyên của màn hình.
    cursor_buffers: HashMap<(CursorShape, u32), MemoryRenderBuffer>,
}

impl UdevData {
    /// App gửi ảnh nằm sẵn trên GPU (dmabuf): thử nhập vào bộ vẽ.
    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        self.renderer.import_dmabuf(dmabuf, None).is_ok()
    }
}

/// Chờ tới khi phiên được hiện (VT của nó lên màn hình): chỉ khi đó mới được điều khiển GPU. Xử lý
/// sự kiện phiên trong một vòng lặp tạm, rồi trả bộ nhận sự kiện lại cho vòng lặp chính.
fn wait_until_active(
    session: &LibSeatSession,
    notifier: LibSeatSessionNotifier,
) -> Result<LibSeatSessionNotifier, Box<dyn std::error::Error>> {
    if session.is_active() {
        return Ok(notifier);
    }
    eprintln!("Màn hình đang thuộc phiên khác (VT khác): chờ tới lượt phiên này…");
    let dispatcher = Dispatcher::new(notifier, |_, _, _: &mut ()| {});
    {
        let mut temp: EventLoop<'_, ()> = EventLoop::try_new()?;
        let token = temp.handle().register_dispatcher(dispatcher.clone())?;
        while !session.is_active() {
            temp.dispatch(Some(Duration::from_secs(1)), &mut ())?;
        }
        temp.handle().remove(token);
    }
    eprintln!("Tới lượt phiên này, mở màn hình.");
    Ok(dispatcher.into_source_inner())
}

pub fn init_udev(event_loop: &mut EventLoop<'static, LoopData>, data: &mut LoopData) -> Result<(), Box<dyn std::error::Error>> {
    let (session, notifier) = LibSeatSession::new().map_err(|e| format!("không mở được phiên đăng nhập (libseat): {e}"))?;
    let notifier = wait_until_active(&session, notifier)?;
    let seat_name = session.seat();

    // GPU chính, mở qua phiên đăng nhập để không cần quyền root.
    let gpu_path = primary_gpu(&seat_name)?
        .or_else(|| all_gpus(&seat_name).ok()?.into_iter().next())
        .ok_or("không tìm thấy GPU nào")?;
    let card = DrmNode::from_path(&gpu_path)?;
    eprintln!("Dùng GPU {}", gpu_path.display());
    let mut session_for_open = session.clone();
    let fd = session_for_open
        .open(&gpu_path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
        .map_err(|e| format!("không mở được {}: {e}", gpu_path.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;

    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let render_node = EGLDevice::device_for_display(&display)
        .ok()
        .and_then(|d| d.try_get_render_node().ok().flatten())
        .unwrap_or(card);
    let context = EGLContext::new(&display)?;
    let renderer = unsafe { GlesRenderer::new(context)? };
    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();

    // App vẽ bằng CPU (wl_shm) và bằng GPU (dmabuf) đều được.
    data.state.shm_state.update_formats(renderer.shm_formats());
    // Báo kèm GPU chính (linux-dmabuf v4+, "default feedback"): Xwayland cần biết GPU nào để vẽ
    // bằng GPU (glamor); thiếu thì mọi app X11 (JetBrains Toolbox…) vẽ bằng CPU, cuộn rất giật.
    let mut dmabuf_state = DmabufState::new();
    let dmabuf_global = match DmabufFeedbackBuilder::new(render_node.dev_id(), renderer.dmabuf_formats()).build() {
        Ok(feedback) => dmabuf_state.create_global_with_default_feedback::<Comp>(&data.display_handle, &feedback),
        Err(e) => {
            eprintln!("Không dựng được dmabuf feedback ({e}), app X11 sẽ vẽ bằng CPU.");
            dmabuf_state.create_global::<Comp>(&data.display_handle, renderer.dmabuf_formats())
        }
    };
    data.state.dmabuf = Some((dmabuf_state, dmabuf_global));
    // presentation-time: báo app khung hình của nó đã lên màn hình lúc nào (xem frame_finish).
    PresentationState::new::<Comp>(&data.display_handle, Clock::<Monotonic>::new().id() as u32);

    let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(render_node));
    let manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        [Fourcc::Abgr8888, Fourcc::Argb8888],
        render_formats,
    );

    // Màn hình làm mới xong một khung: hẹn vẽ khung tiếp theo.
    event_loop
        .handle()
        .insert_source(drm_notifier, |event, metadata, data| match event {
            DrmEvent::VBlank(crtc) => data.state.frame_finish(crtc, metadata.take()),
            DrmEvent::Error(e) => eprintln!("DRM báo lỗi: {e:?}"),
        })
        .map_err(|e| e.error)?;

    // Bàn phím, chuột, touchpad.
    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput.udev_assign_seat(&seat_name).map_err(|_| "libinput không gán được seat")?;
    event_loop
        .handle()
        .insert_source(LibinputInputBackend::new(libinput.clone()), |event, _, data| {
            data.state.process_input_event(event);
        })
        .map_err(|e| e.error)?;

    // Chuyển sang TTY khác rồi quay lại: tạm dừng và khôi phục màn hình, thiết bị nhập.
    event_loop
        .handle()
        .insert_source(notifier, move |event, _, data| match event {
            SessionEvent::PauseSession => {
                libinput.suspend();
                if let Some(u) = data.state.udev.as_mut() {
                    u.manager.pause();
                }
            }
            SessionEvent::ActivateSession => {
                if libinput.resume().is_err() {
                    eprintln!("libinput không khôi phục được thiết bị nhập");
                }
                if let Some(u) = data.state.udev.as_mut() {
                    if let Err(e) = u.manager.activate(false) {
                        eprintln!("Không khôi phục được màn hình: {e}");
                    }
                    u.screens.values_mut().for_each(|s| s.frame_pending = false);
                }
                data.state.queue_redraw();
            }
        })
        .map_err(|e| e.error)?;

    // Cắm/rút màn hình.
    let udev = UdevBackend::new(&seat_name)?;
    event_loop
        .handle()
        .insert_source(udev, move |event, _, data| {
            if let UdevEvent::Changed { device_id } = event {
                if device_id == card.dev_id() {
                    data.state.scan_connectors();
                }
            }
        })
        .map_err(|e| e.error)?;

    data.state.udev = Some(UdevData {
        session,
        renderer,
        manager,
        scanner: DrmScanner::new(),
        screens: HashMap::new(),
        cursor: Cursor::load(),
        cursor_buffers: HashMap::new(),
    });
    data.state.scan_connectors();
    if data.state.space.outputs().next().is_none() {
        return Err("không tìm thấy màn hình nào đang cắm".into());
    }
    Ok(())
}

impl Comp {
    /// Dò lại các cổng màn hình: dựng màn hình mới cắm vào, bỏ màn hình đã rút.
    pub fn scan_connectors(&mut self) {
        let Some(udev) = self.udev.as_mut() else { return };
        let events: Vec<DrmScanEvent> = match udev.scanner.scan_connectors(udev.manager.device()) {
            Ok(result) => result.into_iter().collect(),
            Err(e) => {
                eprintln!("Không dò được cổng màn hình: {e}");
                return;
            }
        };
        for event in events {
            match event {
                DrmScanEvent::Connected { connector, crtc: Some(crtc) } => self.connector_connected(connector, crtc),
                DrmScanEvent::Disconnected { crtc: Some(crtc), .. } => self.connector_disconnected(crtc),
                _ => {}
            }
        }
        self.outputs_changed();
    }

    fn connector_connected(&mut self, connector: connector::Info, crtc: crtc::Handle) {
        let name = format!("{}-{}", connector.interface().as_str(), connector.interface_id());
        let modes = connector.modes();
        let infos: Vec<ModeInfo> = modes
            .iter()
            .map(|m| ModeInfo {
                width: m.size().0,
                height: m.size().1,
                refresh: WlMode::from(*m).refresh,
                preferred: m.mode_type().contains(ModeTypeFlags::PREFERRED),
                interlaced: m.flags().contains(ModeFlags::INTERLACE),
            })
            .collect();
        let choice = self.config.mode_for(&name);
        let picked = pick_mode(&infos, choice).or_else(|| {
            eprintln!("Màn hình {name} không có chế độ {choice:?} đặt trong cấu hình, dùng chế độ tự chọn.");
            pick_mode(&infos, ModeChoice::Auto)
        });
        let Some(preferred) = pick_mode(&infos, ModeChoice::Preferred) else {
            eprintln!("Màn hình {name} không báo chế độ hiển thị nào, bỏ qua.");
            return;
        };
        // Thử chế độ đã chọn trước; card không dựng được thì lùi về chế độ màn hình đề nghị.
        let mut attempts = vec![picked.unwrap_or(preferred)];
        if attempts[0] != preferred {
            attempts.push(preferred);
        }
        let wl_mode = WlMode::from(modes[attempts[0]]);
        let (phys_w, phys_h) = connector.size().unwrap_or((0, 0));
        let output = Output::new(
            name.clone(),
            PhysicalProperties {
                size: (phys_w as i32, phys_h as i32).into(),
                subpixel: connector.subpixel().into(),
                make: "Unknown".into(),
                model: "Unknown".into(),
            },
        );
        let global = output.create_global::<Comp>(&self.display_handle);
        // Tỉ lệ: trong cấu hình, không có thì đoán theo cỡ và độ phân giải màn hình.
        let guess = guess_scale((phys_w as i32, phys_h as i32), (wl_mode.size.w, wl_mode.size.h));
        self.auto_scale.insert(name.clone(), guess);
        let scale = crate::config::normalize_scale(self.preferred_scale(&output));
        // Màn hình mới đặt bên phải các màn hình đã có (outputs_changed xếp lại theo cỡ logic).
        let x = self.space.outputs().fold(0, |acc, o| acc + self.space.output_geometry(o).map_or(0, |g| g.size.w));
        output.set_preferred(WlMode::from(modes[preferred]));
        output.change_current_state(
            Some(wl_mode),
            Some(Transform::Normal),
            Some(OutputScale::Fractional(scale)),
            Some((x, 0).into()),
        );
        self.space.map_output(&output, (x, 0));

        let Some(udev) = self.udev.as_mut() else { return };
        let mut planes = udev.manager.device().planes(&crtc).ok();
        // Như anvil: dùng overlay plane trên card NVIDIA làm hỏng hình.
        let nvidia = udev.manager.device().get_driver().is_ok_and(|d| {
            d.name().to_string_lossy().to_lowercase().contains("nvidia")
                || d.description().to_string_lossy().to_lowercase().contains("nvidia")
        });
        if nvidia {
            if let Some(p) = planes.as_mut() {
                p.overlay.clear();
            }
        }
        let hz = |m: &WlMode| format!("{}×{} @ {:.2} Hz", m.size.w, m.size.h, m.refresh as f64 / 1000.0);
        let mut drm = None;
        for &i in &attempts {
            let mode = modes[i];
            let wl_mode = WlMode::from(mode);
            output.change_current_state(Some(wl_mode), None, None, None);
            match udev.manager.initialize_output::<_, OutputElement>(
                crtc,
                mode,
                &[connector.handle()],
                &output,
                planes.clone(),
                &mut udev.renderer,
                &DrmOutputRenderElements::default(),
            ) {
                Ok(d) => {
                    drm = Some((d, wl_mode));
                    break;
                }
                Err(e) => eprintln!("Không dựng được màn hình {name} ở {}: {e}", hz(&wl_mode)),
            }
        }
        let Some((drm, wl_mode)) = drm else {
            self.space.unmap_output(&output);
            self.display_handle.remove_global::<Comp>(global);
            return;
        };
        // Các tần số có ở cùng độ phân giải, để biết đặt gì cho `mode = …` trong cấu hình.
        let mut rates: Vec<i32> = infos
            .iter()
            .filter(|m| (m.width as i32, m.height as i32) == (wl_mode.size.w, wl_mode.size.h) && !m.interlaced)
            .map(|m| m.refresh)
            .collect();
        rates.sort_unstable_by(|a, b| b.cmp(a));
        rates.dedup();
        let rates: Vec<String> = rates.iter().map(|r| format!("{:.2}", *r as f64 / 1000.0)).collect();
        eprintln!(
            "Màn hình {name}: {}, {phys_w}×{phys_h} mm, tỉ lệ {scale} (tự đoán {guess}); chế độ {choice:?}, có {} Hz",
            hz(&wl_mode),
            rates.join(" / ")
        );
        udev.screens.insert(crtc, Screen::new(output, global, drm));
        self.schedule_render(crtc, Duration::ZERO);
    }

    /// Vẽ màn hình `output` vào một ảnh ẩn rồi đọc điểm ảnh ra (để chụp màn hình): rộng × cao
    /// pixel thật, mỗi điểm ảnh 4 byte R, G, B, A, dòng trên cùng trước. Giống hệt khung đang hiện,
    /// trừ vạch xanh trên khe; có con trỏ nếu `include_cursor`.
    pub fn render_output_pixels(&mut self, output: &Output, include_cursor: bool) -> Result<(i32, i32, Vec<u8>), String> {
        let pointer_pos = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        self.prepare_decorations();
        let shape = self.cursor;
        let out_geo = self.space.output_geometry(output).ok_or("màn hình chưa sẵn sàng")?;
        let mode = output.current_mode().ok_or("màn hình chưa có chế độ hiển thị")?;
        let (w, h) = (mode.size.w, mode.size.h);
        let scale = Scale::from(output.current_scale().fractional_scale());
        let udev = self.udev.as_mut().ok_or("chỉ chụp được khi chạy thẳng trên phần cứng")?;
        let UdevData { renderer, cursor, cursor_buffers, .. } = udev;

        let mut elements: Vec<OutputElement> = Vec::new();
        if include_cursor {
            let pointer = PointerLook { status: &self.cursor_status, shape, pos: pointer_pos };
            elements.extend(cursor_elements(renderer, cursor, cursor_buffers, &pointer, output, out_geo));
        }
        let hide_bar = self.desks.shown_fullscreen().is_some();
        elements.extend(scene_elements(renderer, output, &self.space, &self.lock, Vec::new(), &self.decor, hide_bar)?);

        let pixels = render_to_pixels(renderer, &elements, (w, h), scale)?;
        Ok((w, h, pixels))
    }

    fn connector_disconnected(&mut self, crtc: crtc::Handle) {
        let Some(screen) = self.udev.as_mut().and_then(|u| u.screens.remove(&crtc)) else { return };
        eprintln!("Màn hình {} đã rút.", screen.output.name());
        self.space.unmap_output(&screen.output);
        self.display_handle.remove_global::<Comp>(screen.global);
    }

    /// Có gì đó trên màn hình có thể đã đổi: hẹn vẽ lại mọi màn hình. Màn hình đang rảnh thì vẽ
    /// ngay ở cuối vòng sự kiện này; đang chờ khung trước hiện xong thì vẽ sau vblank. Compositor
    /// chỉ vẽ khi được gọi hàm này (app gửi yêu cầu, bàn phím/chuột, thanh bar ra lệnh, xếp lại cửa
    /// sổ…), nên lúc không ai làm gì thì không tốn CPU.
    pub fn queue_redraw(&mut self) {
        let Some(udev) = self.udev.as_mut() else { return };
        let mut idle = Vec::new();
        for (crtc, screen) in udev.screens.iter_mut() {
            screen.dirty = true;
            if !screen.frame_pending && screen.scheduled.is_none() {
                idle.push(*crtc);
            }
        }
        for crtc in idle {
            self.schedule_render(crtc, Duration::ZERO);
        }
    }

    /// Màn hình đã hiện khung hình vừa đưa lên. Còn thay đổi chưa vẽ thì hẹn vẽ sau ~60% chu kỳ
    /// làm mới (như anvil), để app kịp vẽ xong; không thì nghỉ tới khi có thay đổi.
    ///
    /// Báo các app có hình trong khung vừa hiện: hiện lúc nào (theo đồng hồ của màn hình), chu kỳ làm
    /// mới bao nhiêu (presentation-time). Chromium, Electron (Brave, Slack…) dựa vào đó để vẽ đúng
    /// nhịp màn hình; thiếu thì chúng vẽ 60 hình/giây cả trên màn 100 Hz, chuyển động bị giật.
    fn frame_finish(&mut self, crtc: crtc::Handle, metadata: Option<DrmEventMetadata>) {
        let Some(screen) = self.udev.as_mut().and_then(|u| u.screens.get_mut(&crtc)) else { return };
        screen.frame_pending = false;
        let now = Instant::now();
        let prev_vblank = screen.last_vblank.replace(now);
        if let Some(p) = screen.pending_stat.take() {
            self.stats.presented(p, now, prev_vblank);
        }
        match screen.drm.frame_submitted() {
            Ok(Some(Some(mut feedback))) => {
                let refresh = Refresh::fixed(screen.frame_time());
                let (time, seq, hw) = match metadata {
                    Some(DrmEventMetadata { time: DrmEventTime::Monotonic(t), sequence }) => (t, sequence as u64, true),
                    Some(DrmEventMetadata { sequence, .. }) => (monotonic_now(), sequence as u64, false),
                    None => (monotonic_now(), 0, false),
                };
                let mut flags = wp_presentation_feedback::Kind::Vsync | wp_presentation_feedback::Kind::HwCompletion;
                if hw {
                    flags |= wp_presentation_feedback::Kind::HwClock;
                }
                feedback.presented::<_, Monotonic>(time, refresh, seq, flags);
            }
            Ok(_) => {}
            Err(e) => eprintln!("Lỗi sau khi hiện khung hình: {e:?}"),
        }
        let next = screen.dirty.then(|| screen.frame_time().mul_f64(0.6));
        let shown_locked = std::mem::take(&mut screen.lock_frame_pending).then(|| screen.output.clone());
        if let Some(output) = shown_locked {
            self.lock_frame_shown(&output);
        }
        if let Some(after) = next {
            self.schedule_render(crtc, after);
        }
    }

    /// Hẹn vẽ màn hình `crtc` sau `after` (thay lần hẹn cũ nếu có). Tới giờ mà không còn gì đổi thì
    /// không vẽ.
    fn schedule_render(&mut self, crtc: crtc::Handle, after: Duration) {
        let res = self.loop_handle.insert_source(Timer::from_duration(after), move |_, _, data| {
            if let Some(screen) = data.state.udev.as_mut().and_then(|u| u.screens.get_mut(&crtc)) {
                screen.scheduled = None;
            }
            data.state.render_screen(crtc);
            TimeoutAction::Drop
        });
        let Ok(token) = res else {
            eprintln!("Không hẹn được lần vẽ tiếp theo");
            return;
        };
        match self.udev.as_mut().and_then(|u| u.screens.get_mut(&crtc)) {
            Some(screen) => {
                if let Some(old) = screen.scheduled.replace(token) {
                    self.loop_handle.remove(old);
                }
            }
            None => self.loop_handle.remove(token),
        }
    }

    /// Vẽ một màn hình nếu có thay đổi chưa vẽ. Vẽ xong mà khung hình không khác gì khung đang
    /// hiện (hoặc lỗi) thì chờ một chu kỳ làm mới rồi mới vẽ tiếp, để app vẽ liên tục mà không đổi
    /// gì trên màn hình (cửa sổ bị che…) không kéo compositor chạy vòng vẽ không nghỉ.
    fn render_screen(&mut self, crtc: crtc::Handle) {
        let Some(udev) = self.udev.as_ref() else { return };
        // Đang chờ vblank (frame_finish sẽ hẹn lần vẽ sau), không có gì đổi, hoặc đang ở TTY khác
        // (quay về thì queue_redraw vẽ lại cả).
        if !udev.session.is_active() || !udev.screens.get(&crtc).is_some_and(|s| s.dirty && !s.frame_pending) {
            return;
        }
        let started = Instant::now();
        let pointer_pos = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        let overlay = self.overlay_elements();
        self.prepare_decorations();
        let shape = self.cursor;
        let Some(udev) = self.udev.as_mut() else { return };
        let UdevData { renderer, screens, cursor, cursor_buffers, .. } = udev;
        let Some(screen) = screens.get_mut(&crtc) else { return };
        screen.dirty = false;
        let output = screen.output.clone();
        let Some(out_geo) = self.space.output_geometry(&output) else { return };
        let frame_time = screen.frame_time();

        let mut elements: Vec<OutputElement> = Vec::new();
        // Con trỏ (vẽ trên cùng).
        let pointer = PointerLook { status: &self.cursor_status, shape, pos: pointer_pos };
        elements.extend(cursor_elements(renderer, cursor, cursor_buffers, &pointer, &output, out_geo));
        // Vạch xanh trên khe đang kéo: desktop nằm trên màn hình đầu tiên (toạ độ 0, 0).
        let overlay = if out_geo.loc == (0, 0).into() { overlay } else { Vec::new() };
        // Cửa sổ và thanh bar, hoặc màn khoá.
        let hide_bar = self.desks.shown_fullscreen().is_some();
        match scene_elements(renderer, &output, &self.space, &self.lock, overlay, &self.decor, hide_bar) {
            Ok(scene) => elements.extend(scene),
            Err(e) => {
                eprintln!("Không vẽ được: {e}");
                screen.dirty = true;
                self.schedule_render(crtc, frame_time);
                return;
            }
        }

        let locking = self.lock.awaiting(&output);
        let mut shown_locked = false;
        let (mut queued, mut planes) = (false, (false, false));
        let element_count = elements.len();
        // Không đưa được khung lên (khung không đổi gì, hoặc lỗi): chờ một chu kỳ rồi mới vẽ tiếp.
        let wait = match screen.drm.render_frame(renderer, &elements, CLEAR, FrameFlags::DEFAULT) {
            Ok(result) if !result.is_empty => {
                planes = (matches!(result.primary_element, PrimaryPlaneElement::Element(_)), result.cursor_element.is_some());
                let feedback = presentation_feedback(&self.space, &output, &result.states);
                match screen.drm.queue_frame(Some(feedback)) {
                Ok(()) => {
                    queued = true;
                    screen.frame_pending = true;
                    // Khung che kín chỉ tính là đã hiện khi màn hình làm mới xong (frame_finish).
                    screen.lock_frame_pending = locking;
                    false
                }
                Err(e) => {
                    eprintln!("Không đưa được khung hình lên màn hình: {e:?}");
                    screen.dirty = true;
                    true
                }
                }
            }
            Ok(_) => {
                // Không có gì đổi so với khung đang hiện: nếu đang khoá thì màn hình đã che kín.
                shown_locked = locking;
                true
            }
            Err(e) => {
                eprintln!("Lỗi khi vẽ: {e:?}");
                screen.dirty = true;
                true
            }
        };

        // Số liệu: chỉ vài mốc thời gian vào bộ đệm vòng có sẵn (stats.rs).
        let rendered = crate::stats::Rendered {
            started,
            done: Instant::now(),
            refresh: frame_time,
            queued,
            direct: planes.0,
            cursor_plane: planes.1,
            elements: element_count,
        };
        screen.pending_stat = self.stats.rendered(&output.name(), rendered, screen.last_vblank);

        self.send_frames(&output);
        if shown_locked {
            self.lock_frame_shown(&output);
        }
        if wait {
            self.schedule_render(crtc, frame_time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::renderer::element::Id;
    use smithay::backend::renderer::element::solid::SolidColorRenderElement;
    use smithay::backend::renderer::utils::CommitCounter;

    /// Vẽ nửa trên màu đỏ vào ảnh ẩn trên GPU thật rồi đọc ra: dòng đầu phải đỏ (ảnh không bị lật).
    /// Cần GPU (`/dev/dri/renderD128`): `cargo test -p compositor -- --ignored offscreen`.
    #[test]
    #[ignore]
    fn offscreen_readback_is_upright() {
        let file = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/renderD128").expect("mở GPU");
        let fd = DrmDeviceFd::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)));
        let gbm = GbmDevice::new(fd).expect("gbm");
        let display = unsafe { EGLDisplay::new(gbm).expect("egl display") };
        let context = EGLContext::new(&display).expect("egl context");
        let mut renderer = unsafe { GlesRenderer::new(context).expect("gles") };
        let (w, h) = (8, 6);
        let red = SolidColorRenderElement::new(
            Id::new(),
            Rectangle::new((0, 0).into(), (w, h / 2).into()),
            CommitCounter::default(),
            [1.0, 0.0, 0.0, 1.0],
            Kind::Unspecified,
        );
        let px = render_to_pixels(&mut renderer, &[OutputElement::Solid(red)], (w, h), Scale::from(1.0)).expect("vẽ");
        let at = |x: i32, y: i32| {
            let i = ((y * w + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2]]
        };
        assert_eq!(at(0, 0), [255, 0, 0], "dòng trên cùng phải đỏ");
        assert_eq!(at(w - 1, h / 2 - 1), [255, 0, 0]);
        assert_ne!(at(0, h - 1), [255, 0, 0], "dòng dưới cùng là màu nền");
    }
}
