#![cfg(target_os = "linux")]
//! Backend phần cứng: compositor chạy thẳng trên màn hình (DRM/KMS) và bàn phím, chuột thật
//! (libinput), qua phiên đăng nhập (libseat). Bản gọn của udev.rs trong anvil (Smithay 0.7):
//! chỉ dùng GPU chính, vẽ bằng OpenGL ES, chưa hỗ trợ cắm/rút GPU hay cho mượn màn hình.
//!
//! Phiên được mở trên một VT chưa hiện (ví dụ khởi động bằng systemd rồi mới chuyển VT) thì chưa
//! được điều khiển màn hình: compositor chờ tới khi logind báo tới lượt rồi mới mở GPU.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::compositor::FrameFlags;
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode};
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{ImportDma, ImportMemWl};
use smithay::backend::session::libseat::{LibSeatSession, LibSeatSessionNotifier};
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu};
use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
use smithay::output::{Mode as WlMode, Output, PhysicalProperties, Scale as OutputScale};
use smithay::reexports::calloop::{Dispatcher, EventLoop};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::{ModeTypeFlags, connector, crtc};
use smithay::reexports::input::Libinput;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::utils::{DeviceFd, IsAlive, Logical, Point, Rectangle, Scale, Size, Transform};
use smithay::wayland::compositor::with_states;
use smithay::wayland::dmabuf::DmabufState;
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use crate::LoopData;
use crate::config::guess_scale;
use crate::cursor::Cursor;
use crate::render::{CLEAR, OutputElement, scene_elements};
use crate::state::{Comp, CursorShape};

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;

/// Một màn hình đang chạy.
struct Screen {
    output: Output,
    global: GlobalId,
    drm: DrmOutput<Allocator, Exporter, (), DrmDeviceFd>,
    /// Đã đưa một khung hình lên, đang chờ màn hình làm mới (vblank).
    frame_pending: bool,
    /// Khung hình đang chờ vblank là khung đã che kín (lúc đang khoá): hiện xong thì báo cho khoá.
    lock_frame_pending: bool,
}

pub struct UdevData {
    pub session: LibSeatSession,
    renderer: GlesRenderer,
    manager: DrmOutputManager<Allocator, Exporter, (), DrmDeviceFd>,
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
    let mut dmabuf_state = DmabufState::new();
    let dmabuf_global = dmabuf_state.create_global::<Comp>(&data.display_handle, renderer.dmabuf_formats());
    data.state.dmabuf = Some((dmabuf_state, dmabuf_global));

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
        .insert_source(drm_notifier, |event, _, data| match event {
            DrmEvent::VBlank(crtc) => data.state.frame_finish(crtc),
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
                data.state.render_all();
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
        let Some(mode) = modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).or(modes.first()).copied()
        else {
            eprintln!("Màn hình {name} không báo chế độ hiển thị nào, bỏ qua.");
            return;
        };
        let wl_mode = WlMode::from(mode);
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
        output.set_preferred(wl_mode);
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
        let drm = match udev.manager.initialize_output::<_, OutputElement>(
            crtc,
            mode,
            &[connector.handle()],
            &output,
            planes,
            &mut udev.renderer,
            &DrmOutputRenderElements::default(),
        ) {
            Ok(drm) => drm,
            Err(e) => {
                eprintln!("Không dựng được màn hình {name}: {e}");
                self.space.unmap_output(&output);
                self.display_handle.remove_global::<Comp>(global);
                return;
            }
        };
        eprintln!(
            "Màn hình {name}: {}×{} @ {} Hz, {phys_w}×{phys_h} mm, tỉ lệ {scale} (tự đoán {guess})",
            wl_mode.size.w,
            wl_mode.size.h,
            wl_mode.refresh / 1000
        );
        udev.screens.insert(crtc, Screen { output, global, drm, frame_pending: false, lock_frame_pending: false });
        self.loop_handle.insert_idle(move |data| data.state.render_screen(crtc));
    }

    fn connector_disconnected(&mut self, crtc: crtc::Handle) {
        let Some(screen) = self.udev.as_mut().and_then(|u| u.screens.remove(&crtc)) else { return };
        eprintln!("Màn hình {} đã rút.", screen.output.name());
        self.space.unmap_output(&screen.output);
        self.display_handle.remove_global::<Comp>(screen.global);
    }

    /// Vẽ lại mọi màn hình (sau khi quay về từ TTY khác).
    pub fn render_all(&mut self) {
        let crtcs: Vec<crtc::Handle> = self.udev.as_ref().map(|u| u.screens.keys().copied().collect()).unwrap_or_default();
        for crtc in crtcs {
            self.loop_handle.insert_idle(move |data| data.state.render_screen(crtc));
        }
    }

    /// Màn hình đã hiện khung hình vừa đưa lên: hẹn vẽ khung tiếp theo sau ~60% chu kỳ làm mới
    /// (như anvil), để app kịp vẽ xong.
    fn frame_finish(&mut self, crtc: crtc::Handle) {
        let Some(screen) = self.udev.as_mut().and_then(|u| u.screens.get_mut(&crtc)) else { return };
        screen.frame_pending = false;
        if let Err(e) = screen.drm.frame_submitted() {
            eprintln!("Lỗi sau khi hiện khung hình: {e:?}");
        }
        let refresh = screen.output.current_mode().map_or(60_000, |m| m.refresh.max(1));
        let shown_locked = std::mem::take(&mut screen.lock_frame_pending).then(|| screen.output.clone());
        if let Some(output) = shown_locked {
            self.lock_frame_shown(&output);
        }
        self.schedule_render(crtc, Duration::from_secs_f64(0.6 * 1000.0 / refresh as f64));
    }

    fn schedule_render(&mut self, crtc: crtc::Handle, after: Duration) {
        let timer = Timer::from_duration(after);
        let res = self.loop_handle.insert_source(timer, move |_, _, data| {
            data.state.render_screen(crtc);
            TimeoutAction::Drop
        });
        if res.is_err() {
            eprintln!("Không hẹn được lần vẽ tiếp theo");
        }
    }

    /// Vẽ một màn hình nếu có gì thay đổi. Không có gì đổi thì thử lại ở chu kỳ làm mới sau.
    pub fn render_screen(&mut self, crtc: crtc::Handle) {
        let pointer_pos = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        let overlay = self.overlay_elements();
        self.prepare_decorations();
        let shape = self.cursor;
        let Some(udev) = self.udev.as_mut() else { return };
        let UdevData { renderer, screens, cursor, cursor_buffers, .. } = udev;
        let Some(screen) = screens.get_mut(&crtc) else { return };
        if screen.frame_pending {
            return; // đang chờ vblank; frame_finish sẽ hẹn lần vẽ sau
        }
        let output = screen.output.clone();
        let Some(out_geo) = self.space.output_geometry(&output) else { return };
        let scale = Scale::from(output.current_scale().fractional_scale());
        let refresh = output.current_mode().map_or(60_000, |m| m.refresh.max(1));
        let frame_time = Duration::from_secs_f64(1000.0 / refresh as f64);

        let mut elements: Vec<OutputElement> = Vec::new();
        // Con trỏ (vẽ trên cùng).
        if out_geo.to_f64().contains(pointer_pos) {
            let pos = pointer_pos - out_geo.loc.to_f64();
            match &self.cursor_status {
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
                    let size: Size<i32, Logical> = (
                        (image.width as f64 * per_px).round() as i32,
                        (image.height as f64 * per_px).round() as i32,
                    )
                        .into();
                    let hotspot = Point::<f64, Logical>::from((image.xhot as f64 * per_px, image.yhot as f64 * per_px));
                    let at = (pos - hotspot).to_physical(scale);
                    match MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        at,
                        buffer,
                        None,
                        Some(src),
                        Some(size),
                        Kind::Cursor,
                    ) {
                        Ok(el) => elements.push(OutputElement::Memory(el)),
                        Err(e) => eprintln!("Không vẽ được con trỏ: {e:?}"),
                    }
                }
            }
        }
        // Vạch xanh trên khe đang kéo: desktop nằm trên màn hình đầu tiên (toạ độ 0, 0).
        let overlay = if out_geo.loc == (0, 0).into() { overlay } else { Vec::new() };
        // Cửa sổ và thanh bar, hoặc màn khoá.
        match scene_elements(renderer, &output, &self.space, &self.lock, overlay, &self.decor) {
            Ok(scene) => elements.extend(scene),
            Err(e) => {
                eprintln!("Không vẽ được: {e}");
                return;
            }
        }

        let locking = self.lock.awaiting(&output);
        let mut shown_locked = false;
        let retry = match screen.drm.render_frame(renderer, &elements, CLEAR, FrameFlags::DEFAULT) {
            Ok(result) if !result.is_empty => match screen.drm.queue_frame(()) {
                Ok(()) => {
                    screen.frame_pending = true;
                    // Khung che kín chỉ tính là đã hiện khi màn hình làm mới xong (frame_finish).
                    screen.lock_frame_pending = locking;
                    false
                }
                Err(e) => {
                    eprintln!("Không đưa được khung hình lên màn hình: {e:?}");
                    true
                }
            },
            Ok(_) => {
                // Không có gì đổi so với khung đang hiện: nếu đang khoá thì màn hình đã che kín.
                shown_locked = locking;
                true
            }
            Err(e) => {
                eprintln!("Lỗi khi vẽ: {e:?}");
                true
            }
        };

        self.send_frames(&output);
        if shown_locked {
            self.lock_frame_shown(&output);
        }
        if retry {
            self.schedule_render(crtc, frame_time);
        }
    }
}
