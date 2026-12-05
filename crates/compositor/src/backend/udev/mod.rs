#![cfg(target_os = "linux")]
//! Backend phần cứng: compositor chạy thẳng trên màn hình (DRM/KMS) và bàn phím, chuột thật
//! (libinput), qua phiên đăng nhập (libseat). Bản gọn của udev.rs trong anvil (Smithay 0.7):
//! chỉ dùng GPU chính, vẽ bằng OpenGL ES, chưa hỗ trợ cắm/rút GPU hay cho mượn màn hình.
//!
//! Phiên được mở trên một VT chưa hiện (ví dụ khởi động bằng systemd rồi mới chuyển VT) thì chưa
//! được điều khiển màn hình: compositor chờ tới khi logind báo tới lượt rồi mới mở GPU.

mod capture;
mod connectors;
mod frames;

use std::any::Any;
use std::collections::HashMap;
use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::DrmOutputManager;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode};
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{ImportDma, ImportMemWl};
use smithay::backend::session::libseat::{LibSeatSession, LibSeatSessionNotifier};
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::backend::drm::output::DrmOutputRenderElements;
use smithay::output::{Mode as WlMode, Output};
use smithay::reexports::calloop::{Dispatcher, EventLoop, LoopHandle};
use smithay::reexports::drm::control::Device as _;
use smithay::reexports::drm::control::crtc;
use smithay::reexports::input::Libinput;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Clock, DeviceFd, Monotonic};
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState};
use smithay::wayland::presentation::PresentationState;
use smithay_drm_extras::drm_scanner::DrmScanner;

use self::frames::Screen;
use crate::state::LoopData;
use crate::render::backend::Backend;
use crate::render::cursor::{Cursor, PointerLook};
use crate::render::elements::{OutputElement, Scene};
use crate::domain::config::ModeInfo;
use crate::domain::input::CursorShape;
use crate::state::Comp;

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
/// Đi kèm mỗi khung hình đưa lên màn hình: báo app khung của nó đã hiện lúc nào (presentation-time).
type Feedback = Option<OutputPresentationFeedback>;

/// Backend phần cứng: GPU, các màn hình đang chạy, con trỏ.
pub struct Udev {
    session: LibSeatSession,
    renderer: GlesRenderer,
    manager: DrmOutputManager<Allocator, Exporter, Feedback, DrmDeviceFd>,
    scanner: DrmScanner,
    screens: HashMap<crtc::Handle, Screen>,
    cursor: Cursor,
    /// Ảnh con trỏ đã nạp lên GPU, theo hình và tỉ lệ nguyên của màn hình.
    cursor_buffers: HashMap<(CursorShape, u32), MemoryRenderBuffer>,
    /// Để hẹn giờ vẽ (vẽ ngay, sau vblank, sau một chu kỳ làm mới).
    loop_handle: LoopHandle<'static, LoopData>,
    /// GPU dựng cảnh: ghi vào buffer của app (`import_dmabuf`), báo cho app trong linux-dmabuf feedback.
    render_node: DrmNode,
    /// Night Light: hệ số nhân cho đỏ, xanh lá, xanh dương đang đặt lên bảng gamma của mọi màn hình.
    whitepoint: [f64; 3],
    /// Đã báo lỗi đặt bảng gamma (chỉ báo một lần).
    gamma_error: bool,
}

/// Backend đang chạy là backend phần cứng: lấy lại kiểu cụ thể (trong các callback backend này tự
/// đăng ký: vblank, hẹn giờ vẽ, phiên đăng nhập, cắm rút màn hình).
fn udev_of(backend: &mut Box<dyn Backend>) -> Option<&mut Udev> {
    let any: &mut dyn Any = &mut **backend;
    any.downcast_mut::<Udev>()
}

impl Backend for Udev {
    /// Compositor chỉ vẽ khi được gọi hàm này (app gửi yêu cầu, bàn phím/chuột, thanh bar ra lệnh,
    /// xếp lại cửa sổ…), nên lúc không ai làm gì thì không tốn CPU.
    fn queue_redraw(&mut self) {
        self.mark_all_dirty();
    }

    fn capture(&mut self, output: &Output, scene: &Scene<'_>, pointer: Option<&PointerLook<'_>>) -> Result<(i32, i32, Vec<u8>), String> {
        self.capture_output(output, scene, pointer)
    }

    /// Nhập được thì ghi GPU dựng cảnh vào buffer (như niri): Smithay chỉ đưa thẳng buffer của app lên
    /// màn hình (direct scanout, mặt phẳng phủ) khi buffer có GPU trùng với GPU của bộ xuất khung, mà
    /// lúc app gửi buffer nó không tự ghi. Thiếu bước này thì không buffer nào của app được thử đưa
    /// thẳng lên, và app cũng không bao giờ được báo định dạng hiện thẳng được.
    fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        let ok = self.renderer.import_dmabuf(dmabuf, None).is_ok();
        if ok && dmabuf.node().is_none() {
            dmabuf.set_node(self.render_node);
        }
        ok
    }

    /// Smithay giữ ảnh đã nhập tới lần commit sau, nên lúc dựng cảnh không phải nhập lại.
    fn import_surface(&mut self, surface: &WlSurface) {
        if !self.session.is_active() {
            return;
        }
        // Lỗi (ảnh hỏng) thì Smithay tự ghi log; lúc dựng cảnh sẽ thử nhập lại như trước.
        let _ = smithay::backend::renderer::utils::import_surface_tree(&mut self.renderer, surface);
    }

    fn change_vt(&mut self, vt: i32) {
        if let Err(e) = self.session.change_vt(vt) {
            eprintln!("Không chuyển được sang TTY {vt}: {e}");
        }
    }

    fn gamma_supported(&self) -> bool {
        let dev = self.manager.device();
        self.screens.keys().any(|c| dev.get_crtc(*c).is_ok_and(|i| i.gamma_length() > 1))
    }

    fn set_whitepoint(&mut self, rgb: [f64; 3]) {
        self.whitepoint = rgb;
        let crtcs: Vec<crtc::Handle> = self.screens.keys().copied().collect();
        for crtc in crtcs {
            self.apply_gamma(crtc, rgb);
        }
    }

    /// Tắt: mọi màn hình tắt CRTC (DPMS off). Bật: đặt lại màu Night Light, vẽ lại; khung đầu tiên
    /// bật CRTC lên.
    fn set_screens_power(&mut self, on: bool) {
        if !self.session.is_active() {
            return; // đang ở TTY khác: quay về thì vẽ lại cả (ActivateSession)
        }
        if on {
            let crtcs: Vec<crtc::Handle> = self.screens.keys().copied().collect();
            for crtc in crtcs {
                self.reapply_gamma(crtc);
            }
            self.mark_all_dirty();
        } else {
            self.power_off_screens();
        }
    }

    fn output_modes(&self, output: &Output) -> Vec<ModeInfo> {
        self.screens.values().find(|s| &s.output == output).map_or_else(Vec::new, |s| s.modes.iter().map(connectors::mode_info).collect())
    }

    /// Đặt chế độ mới cho card (DRM modeset ở khung hình kế tiếp; Smithay thử trước, chế độ card
    /// hay cổng không chạy được thì báo lỗi ngay), đổi bộ đệm vẽ theo cỡ mới, rồi vẽ lại.
    fn set_mode(&mut self, output: &Output, index: usize) -> Result<WlMode, String> {
        let Udev { screens, renderer, .. } = self;
        let Some((&crtc, screen)) = screens.iter_mut().find(|(_, s)| &s.output == output) else {
            return Err(format!("không còn màn hình {}", output.name()));
        };
        let mode = *screen.modes.get(index).ok_or("màn hình không có chế độ đó")?;
        let wl = WlMode::from(mode);
        screen
            .drm
            .use_mode(mode, renderer, &DrmOutputRenderElements::<GlesRenderer, OutputElement>::default())
            .map_err(|e| format!("card không dựng được {}×{} @ {:.2} Hz: {e}", wl.size.w, wl.size.h, wl.refresh as f64 / 1000.0))?;
        output.change_current_state(Some(wl), None, None, None);
        screen.forget_shown();
        // Đặt lại chế độ có thể trả bảng gamma về mặc định: đặt lại màu Night Light.
        self.reapply_gamma(crtc);
        self.mark_all_dirty();
        Ok(wl)
    }
}

impl Udev {
    /// Đặt bảng gamma cho màn hình `crtc` (legacy SETGAMMA: card nào cũng có, kể cả driver atomic,
    /// kernel tự đổi thành GAMMA_LUT). Chỉ làm được khi phiên đang giữ màn hình.
    fn apply_gamma(&mut self, crtc: crtc::Handle, rgb: [f64; 3]) {
        if !self.session.is_active() {
            return;
        }
        let dev = self.manager.device();
        let Ok(info) = dev.get_crtc(crtc) else { return };
        let len = info.gamma_length() as usize;
        if len < 2 {
            return;
        }
        let [r, g, b] = crate::domain::night_light::ramps(len, rgb);
        if let Err(e) = dev.set_gamma(crtc, &r, &g, &b)
            && !self.gamma_error
        {
            self.gamma_error = true;
            eprintln!("Night Light: không đặt được bảng gamma ({e}).");
        }
    }

    /// Màn hình vừa dựng (cắm vào) hoặc dựng lại: đặt màu Night Light, kể cả màu gốc (phiên khác,
    /// như KDE bật Night Light, có thể để lại bảng gamma vàng trên card).
    pub(super) fn reapply_gamma(&mut self, crtc: crtc::Handle) {
        let rgb = self.whitepoint;
        self.apply_gamma(crtc, rgb);
    }

    /// Trả màu gốc cho mọi màn hình trước khi nhường màn hình (sang TTY khác, thoát phiên): chỗ
    /// khác (TTY, phiên KDE) không phải mang màu vàng của phiên này.
    fn reset_gamma(&mut self) {
        if self.whitepoint != [1.0; 3] {
            let crtcs: Vec<crtc::Handle> = self.screens.keys().copied().collect();
            for crtc in crtcs {
                self.apply_gamma(crtc, [1.0; 3]);
            }
        }
    }
}

impl Drop for Udev {
    fn drop(&mut self) {
        self.reset_gamma();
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
            DrmEvent::VBlank(crtc) => frames::frame_finish(&mut data.state, crtc, metadata.take()),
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
                if let Some(u) = udev_of(&mut data.state.backend) {
                    u.reset_gamma();
                    u.manager.pause();
                }
            }
            SessionEvent::ActivateSession => {
                if libinput.resume().is_err() {
                    eprintln!("libinput không khôi phục được thiết bị nhập");
                }
                if let Some(u) = udev_of(&mut data.state.backend) {
                    if let Err(e) = u.manager.activate(false) {
                        eprintln!("Không khôi phục được màn hình: {e}");
                    }
                    u.screens.values_mut().for_each(|s| {
                        s.frame_pending = false;
                        s.forget_shown();
                    });
                }
                // Phiên khác (KDE…) có thể đã đổi bảng gamma: đặt lại màu Night Light của phiên này.
                data.state.night_reapply();
                // Màn hình tắt rồi sang TTY khác: quay về thì sáng như thường.
                data.state.screens_off = false;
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
                    connectors::scan_connectors(&mut data.state);
                }
            }
        })
        .map_err(|e| e.error)?;

    data.state.backend = Box::new(Udev {
        session,
        renderer,
        manager,
        scanner: DrmScanner::new(),
        screens: HashMap::new(),
        cursor: Cursor::load(),
        cursor_buffers: HashMap::new(),
        loop_handle: event_loop.handle(),
        render_node,
        whitepoint: [1.0; 3],
        gamma_error: false,
    });
    connectors::scan_connectors(&mut data.state);
    if data.state.space.outputs().next().is_none() {
        return Err("không tìm thấy màn hình nào đang cắm".into());
    }
    Ok(())
}

