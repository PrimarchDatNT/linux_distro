#![cfg(target_os = "linux")]
//! Vẽ từng màn hình theo nhịp làm mới: hẹn vẽ khi có thay đổi, vẽ, đưa khung lên (DRM), và khi màn
//! hình hiện xong (vblank) thì báo app (presentation-time) và hẹn khung sau.

use std::time::{Duration, Instant};

use smithay::backend::drm::compositor::{FrameFlags, PrimaryPlaneElement};
use smithay::backend::drm::output::DrmOutput;
use smithay::backend::drm::{DrmDeviceFd, DrmEventMetadata, DrmEventTime};
use smithay::backend::session::Session;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::renderer::element::utils::select_dmabuf_feedback;
use smithay::backend::renderer::element::{Element, Id, RenderElementStates, default_primary_scanout_output_compare};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::utils::CommitCounter;
use smithay::desktop::utils::{
    OutputPresentationFeedback, surface_presentation_feedback_flags_from_states, surface_primary_scanout_output,
    update_surface_primary_scanout_output,
};
use smithay::desktop::{Space, Window, layer_map_for_output};
use smithay::output::Output;
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode as LoopMode, PostAction, RegistrationToken};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::drm::control::{Mode as DrmMode, crtc};
use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Buffer as BufferCoords, Clock, Monotonic, Physical, Rectangle, Scale, Transform};
use smithay::wayland::compositor::SurfaceData;
use smithay::wayland::dmabuf::{DmabufFeedback, DmabufFeedbackBuilder};
use smithay::wayland::presentation::Refresh;

use super::{Allocator, Exporter, Feedback, Udev, udev_of, upload};
use crate::domain::stats::Pending;
use crate::render::cursor::{PointerLook, cursor_elements};
use crate::render::elements::{CLEAR, OutputElement, Scene};
use crate::state::Comp;

/// Một màn hình đang chạy.
pub(super) struct Screen {
    pub(super) output: Output,
    pub(super) global: GlobalId,
    pub(super) drm: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>,
    /// Các chế độ màn hình nhận, theo thứ tự màn hình báo (để đổi chế độ lúc đang chạy).
    pub(super) modes: Vec<DrmMode>,
    /// Đã đưa một khung hình lên, đang chờ màn hình làm mới (vblank).
    pub(super) frame_pending: bool,
    /// Khung hình đang chờ vblank là khung đã che kín (lúc đang khoá): hiện xong thì báo cho khoá.
    lock_frame_pending: bool,
    /// Có thay đổi chưa vẽ (xem `Comp::queue_redraw`).
    dirty: bool,
    /// Lần vẽ đã hẹn: ngay, sau vblank, hoặc sau một chu kỳ làm mới khi lần vẽ trước không có gì đổi.
    scheduled: Option<RegistrationToken>,
    /// Lần màn hình hiện khung gần nhất, và khung đang chờ hiện (số liệu, `domain::stats`).
    last_vblank: Option<Instant>,
    pending_stat: Option<crate::domain::stats::Pending>,
    /// Thời gian dựng cảnh gần đây: quyết định đợi bao lâu sau vblank rồi mới vẽ khung kế tiếp.
    pacing: crate::domain::pacing::Pacing,
    /// Cảnh của khung đang hiện (hay sắp hiện): cảnh mới y hệt thì không vẽ lại (`render_screen`).
    shown: Option<Vec<ElementKey>>,
    /// Định dạng ảnh báo cho app trên màn hình này (linux-dmabuf feedback), `None` nếu không dựng được.
    pub(super) feedback: Option<ScreenFeedback>,
    /// Cổng vừa báo rút: hẹn giờ bỏ màn hình, trừ khi nó cắm lại kịp (`connectors::UNPLUG_GRACE`).
    pub(super) unplugged: Option<RegistrationToken>,
}

/// Những gì quyết định hình của một phần tử trong cảnh: cùng hết (và cùng thứ tự) với khung đang hiện
/// thì vẽ lại cũng ra y hệt. Như cách Smithay tính vùng thay đổi: app gửi khung mới thì `commit` tăng.
#[derive(Debug, PartialEq)]
struct ElementKey {
    id: Id,
    commit: CommitCounter,
    geometry: Rectangle<i32, Physical>,
    src: Rectangle<f64, BufferCoords>,
    transform: Transform,
    alpha: u32,
}

fn scene_keys(elements: &[OutputElement], scale: Scale<f64>) -> Vec<ElementKey> {
    elements
        .iter()
        .map(|e| ElementKey {
            id: e.id().clone(),
            commit: e.current_commit(),
            geometry: e.geometry(scale),
            src: e.src(),
            transform: e.transform(),
            alpha: e.alpha().to_bits(),
        })
        .collect()
}

/// Định dạng ảnh báo cho app có hình trên một màn hình (linux-dmabuf v4, theo từng bề mặt): thường
/// thì chỉ cần GPU đọc được (`render`); khi phần tử của app được đưa thẳng lên màn hình, hay đã thử mà
/// định dạng không hợp (`select_dmabuf_feedback`), thì báo thêm các định dạng màn hình hiện thẳng được
/// (`scanout`, ưu tiên trước). App như mpv, trình duyệt khi toàn màn hình đổi sang định dạng đó, và
/// khung hình của nó lên thẳng màn hình, compositor không phải dựng cảnh (direct scanout).
pub(super) struct ScreenFeedback {
    render: DmabufFeedback,
    scanout: DmabufFeedback,
}

impl ScreenFeedback {
    /// `render_node`: GPU dựng cảnh; `render_formats`: định dạng nó đọc được.
    pub(super) fn new(
        drm: &DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>,
        render_node: libc::dev_t,
        render_formats: &FormatSet,
    ) -> Option<Self> {
        let (card, planes) = drm.with_compositor(|c| (c.surface().device_fd().dev_id().ok(), c.surface().planes().clone()));
        // Chỉ các định dạng vừa hiện thẳng được (mặt phẳng chính, mặt phẳng phủ), vừa dựng cảnh được
        // (lỡ không đưa thẳng lên được thì compositor vẫn vẽ được ảnh đó).
        let scanout: FormatSet = planes
            .primary
            .iter()
            .chain(planes.overlay.iter())
            .flat_map(|p| p.formats.iter().copied())
            .filter(|f| render_formats.contains(f))
            .collect();
        let base = DmabufFeedbackBuilder::new(render_node, render_formats.iter().copied());
        let render = base.clone().build().ok()?;
        let scanout = base.add_preference_tranche(card?, Some(TrancheFlags::Scanout), scanout).build().ok()?;
        Some(Self { render, scanout })
    }
}

/// Báo định dạng ảnh cho các app có hình trên màn hình `output` sau một lần vẽ (`states`: phần tử nào
/// đã được đưa thẳng lên màn hình, phần tử nào thử mà không được). Smithay chỉ gửi khi khác lần trước.
fn send_dmabuf_feedback(space: &Space<Window>, output: &Output, states: &RenderElementStates, feedback: &ScreenFeedback) {
    let select = |surface: &WlSurface, _: &SurfaceData| select_dmabuf_feedback(surface, states, &feedback.render, &feedback.scanout);
    for window in space.elements() {
        if space.outputs_for_element(window).contains(output) {
            window.send_dmabuf_feedback(output, surface_primary_scanout_output, select);
        }
    }
    for layer in layer_map_for_output(output).layers() {
        layer.send_dmabuf_feedback(output, surface_primary_scanout_output, select);
    }
}

impl Screen {
    /// Khung đang hiện có thể không còn như đã nhớ (đổi chế độ, quay lại từ TTY khác): lần tới vẽ lại.
    pub(super) fn forget_shown(&mut self) {
        self.shown = None;
    }

    pub(super) fn new(output: Output, global: GlobalId, drm: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>, modes: Vec<DrmMode>) -> Self {
        Self {
            output,
            global,
            drm,
            modes,
            frame_pending: false,
            lock_frame_pending: false,
            dirty: true,
            scheduled: None,
            last_vblank: None,
            pending_stat: None,
            pacing: Default::default(),
            shown: None,
            feedback: None,
            unplugged: None,
        }
    }

    /// Một chu kỳ làm mới của màn hình.
    fn frame_time(&self) -> Duration {
        let refresh = self.output.current_mode().map_or(60_000, |m| m.refresh.max(1));
        Duration::from_secs_f64(1000.0 / refresh as f64)
    }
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

impl Udev {
    /// Có gì đó có thể đã đổi: đánh dấu mọi màn hình cần vẽ lại. Màn hình đang rảnh thì vẽ ngay ở
    /// cuối vòng sự kiện này; đang chờ khung trước hiện xong thì vẽ sau vblank.
    pub(super) fn mark_all_dirty(&mut self) {
        let mut idle = Vec::new();
        for (crtc, screen) in self.screens.iter_mut() {
            screen.dirty = true;
            if !screen.frame_pending && screen.scheduled.is_none() {
                idle.push(*crtc);
            }
        }
        for crtc in idle {
            self.schedule_render(crtc, Duration::ZERO);
        }
    }

    /// Tắt mọi màn hình (`Backend::set_screens_power`): tắt CRTC (DPMS off; Smithay bỏ khung đang
    /// chờ), huỷ lần vẽ đã hẹn, quên cảnh đang hiện để lúc bật lại vẽ khung mới.
    pub(super) fn power_off_screens(&mut self) {
        for screen in self.screens.values_mut() {
            if let Some(token) = screen.scheduled.take() {
                self.loop_handle.remove(token);
            }
            if let Err(e) = screen.drm.with_compositor(|c| c.clear()) {
                eprintln!("Không tắt được màn hình {}: {e}", screen.output.name());
            }
            screen.frame_pending = false;
            screen.lock_frame_pending = false;
            screen.forget_shown();
        }
    }

    /// Hẹn vẽ màn hình `crtc` sau `after` (thay lần hẹn cũ nếu có). Tới giờ mà không còn gì đổi thì
    /// không vẽ.
    pub(super) fn schedule_render(&mut self, crtc: crtc::Handle, after: Duration) {
        let res = self.loop_handle.insert_source(Timer::from_duration(after), move |_, _, data| {
            if let Some(screen) = udev_of(&mut data.state.backend).and_then(|u| u.screens.get_mut(&crtc)) {
                screen.scheduled = None;
            }
            render_screen(&mut data.state, crtc);
            TimeoutAction::Drop
        });
        let Ok(token) = res else {
            eprintln!("Không hẹn được lần vẽ tiếp theo");
            return;
        };
        match self.screens.get_mut(&crtc) {
            Some(screen) => {
                if let Some(old) = screen.scheduled.replace(token) {
                    self.loop_handle.remove(old);
                }
            }
            None => self.loop_handle.remove(token),
        }
    }
}

/// Màn hình đã hiện khung hình vừa đưa lên. Còn thay đổi chưa vẽ thì hẹn vẽ sau một lúc, để app
/// kịp vẽ xong mà vẫn chừa đủ thời gian dựng cảnh trước vblank kế tiếp (`domain::pacing`: 60 Hz đợi
/// 10 ms, 100 Hz đợi 4 ms, ít hơn nếu gần đây dựng cảnh lâu); không thì nghỉ tới khi có thay đổi.
///
/// Báo các app có hình trong khung vừa hiện: hiện lúc nào (theo đồng hồ của màn hình), chu kỳ làm
/// mới bao nhiêu (presentation-time). Chromium, Electron (Brave, Slack…) dựa vào đó để vẽ đúng
/// nhịp màn hình; thiếu thì chúng vẽ 60 hình/giây cả trên màn 100 Hz, chuyển động bị giật.
pub(super) fn frame_finish(state: &mut Comp, crtc: crtc::Handle, metadata: Option<DrmEventMetadata>) {
    let Some(screen) = udev_of(&mut state.backend).and_then(|u| u.screens.get_mut(&crtc)) else { return };
    screen.frame_pending = false;
    let now = Instant::now();
    let prev_vblank = screen.last_vblank.replace(now);
    if let Some(p) = screen.pending_stat.take() {
        state.stats.presented(p, now, prev_vblank);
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
    let next = screen.dirty.then(|| screen.pacing.delay(screen.frame_time(), now));
    let shown_locked = std::mem::take(&mut screen.lock_frame_pending).then(|| screen.output.clone());
    if let Some(output) = shown_locked {
        state.lock_frame_shown(&output);
    }
    if let (Some(after), Some(udev)) = (next, udev_of(&mut state.backend)) {
        udev.schedule_render(crtc, after);
    }
}

/// Chép lên GPU ảnh của các app đã gửi khung mới từ lần vẽ trước (`upload`), một lần cho mọi commit
/// trong khoảng đó. Chỉ app đang hiện trên một màn hình; app đang ẩn (desk khác) giữ lại, hiện lên thì
/// chép (lúc đó vẫn được tính vào số liệu). Trả thời gian và số byte đã chép.
fn import_pending(state: &mut Comp) -> (Duration, u64) {
    let Some(udev) = udev_of(&mut state.backend) else { return (Duration::ZERO, 0) };
    if udev.imports.is_empty() {
        return (Duration::ZERO, 0);
    }
    let pending = std::mem::take(&mut udev.imports);
    let (shown, hidden): (Vec<WlSurface>, Vec<WlSurface>) =
        pending.into_iter().filter(|s| s.is_alive()).partition(|s| state.shown_on_screen(s));
    let Some(udev) = udev_of(&mut state.backend) else { return (Duration::ZERO, 0) };
    udev.imports.extend(hidden);
    let started = Instant::now();
    let bytes = shown.iter().map(|s| upload::import_tree(&mut udev.renderer, s)).sum();
    (started.elapsed(), bytes)
}

/// Chờ fence của khung vừa đưa lên (không chặn): xong thì ghi GPU xong sau CPU bao lâu vào số liệu và
/// vào nhịp vẽ của màn hình. GPU không xuất được fence thì nhịp vẽ giữ khoản chừa cố định.
fn watch_gpu(handle: &LoopHandle<'static, crate::state::LoopData>, crtc: crtc::Handle, pending: Pending, done: Instant, sync: &SyncPoint) {
    let Some(fd) = sync.export() else { return };
    let source = Generic::new(fd, Interest::READ, LoopMode::OneShot);
    let res = handle.insert_source(source, move |_, fd, data| {
        let at = upload::signaled_at(std::os::fd::AsFd::as_fd(fd.as_ref())).unwrap_or_else(Instant::now);
        let tail = at.saturating_duration_since(done);
        data.state.stats.gpu_done(pending, tail);
        if let Some(screen) = udev_of(&mut data.state.backend).and_then(|u| u.screens.get_mut(&crtc)) {
            screen.pacing.record_gpu(tail, Instant::now());
        }
        Ok(PostAction::Remove)
    });
    if let Err(e) = res {
        eprintln!("Không theo dõi được fence của khung: {e}");
    }
}

/// Vẽ một màn hình nếu có thay đổi chưa vẽ. Vẽ xong mà khung hình không khác gì khung đang
/// hiện (hoặc lỗi) thì chờ một chu kỳ làm mới rồi mới vẽ tiếp, để app vẽ liên tục mà không đổi
/// gì trên màn hình (cửa sổ bị che…) không kéo compositor chạy vòng vẽ không nghỉ.
pub(super) fn render_screen(state: &mut Comp, crtc: crtc::Handle) {
    // Màn hình đang tắt: bật lại thì `set_screens_power` vẽ lại cả.
    if state.screens_off {
        return;
    }
    let Some(udev) = udev_of(&mut state.backend) else { return };
    // Đang chờ vblank (frame_finish sẽ hẹn lần vẽ sau), không có gì đổi, đang ở TTY khác (quay về thì
    // queue_redraw vẽ lại cả), hoặc cổng vừa báo rút (card vẫn phát khung cuối; cắm lại kịp thì vẽ tiếp,
    // `connectors::replugged`).
    if !udev.session.is_active() || !udev.screens.get(&crtc).is_some_and(|s| s.dirty && !s.frame_pending && s.unplugged.is_none()) {
        return;
    }
    let started = Instant::now();
    let (import, uploaded) = import_pending(state);
    let pointer_pos = state.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
    let overlay = state.overlay_elements();
    state.prepare_decorations();
    let shape = state.cursor;
    let Some(udev) = udev_of(&mut state.backend) else { return };
    let Udev { renderer, screens, cursor, cursor_buffers, loop_handle, .. } = udev;
    let Some(screen) = screens.get_mut(&crtc) else { return };
    screen.dirty = false;
    let output = screen.output.clone();
    let Some(out_geo) = state.space.output_geometry(&output) else { return };
    let frame_time = screen.frame_time();

    let mut elements: Vec<OutputElement> = Vec::new();
    // Con trỏ (vẽ trên cùng).
    let pointer = PointerLook { status: &state.cursor_status, shape, pos: pointer_pos, dnd_icon: state.dnd_icon.as_ref() };
    elements.extend(cursor_elements(renderer, cursor, cursor_buffers, &pointer, &output, out_geo));
    // Vạch xanh trên khe đang kéo: desktop nằm trên màn hình đầu tiên (toạ độ 0, 0).
    let overlay = if out_geo.loc == (0, 0).into() { overlay } else { Vec::new() };
    // Cửa sổ và thanh bar, hoặc màn khoá.
    let scene = Scene { space: &state.space, lock: &state.lock, decor: &state.deco_cache, hide_bar: state.desks.shown_fullscreen().is_some() };
    match scene.elements(renderer, &output, overlay) {
        Ok(scene) => elements.extend(scene),
        Err(e) => {
            eprintln!("Không vẽ được: {e}");
            screen.dirty = true;
            udev.schedule_render(crtc, frame_time);
            return;
        }
    }

    let locking = state.lock.awaiting(&output);
    let mut shown_locked = false;
    let (mut queued, mut planes) = (false, (false, false));
    // Fence của khung vừa vẽ vào bộ đệm màn hình (không có khi đưa thẳng ảnh của app lên).
    let mut gpu_sync = None;
    let element_count = elements.len();
    // Cảnh y hệt khung đang hiện (app chỉ gửi tin không đổi gì trên màn hình, như trả lời frame
    // callback): không vẽ. Smithay thì vẫn vẽ lại vào bộ đệm còn lại của màn hình (khung trước nữa) và
    // đưa lên, nên mỗi khung video từng bị đưa lên hai lần.
    let keys = scene_keys(&elements, output.current_scale().fractional_scale().into());
    let unchanged = screen.shown.as_ref() == Some(&keys);
    // Đưa thẳng ảnh của app lên mặt phẳng chính kể cả khi định dạng khác bộ đệm của màn hình (như niri).
    let flags = FrameFlags::DEFAULT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY;
    // Không đưa được khung lên (khung không đổi gì, hoặc lỗi): chờ một chu kỳ rồi mới vẽ tiếp.
    let wait = if unchanged {
        shown_locked = locking;
        true
    } else {
        match screen.drm.render_frame(renderer, &elements, CLEAR, flags) {
            Ok(result) if !result.is_empty => {
                planes = (matches!(result.primary_element, PrimaryPlaneElement::Element(_)), result.cursor_element.is_some());
                let sync = match &result.primary_element {
                    PrimaryPlaneElement::Swapchain(e) => Some(e.sync.clone()),
                    PrimaryPlaneElement::Element(_) => None,
                };
                if let Some(fb) = &screen.feedback {
                    send_dmabuf_feedback(&state.space, &output, &result.states, fb);
                }
                let feedback = presentation_feedback(&state.space, &output, &result.states);
                match screen.drm.queue_frame(Some(feedback)) {
                    Ok(()) => {
                        queued = true;
                        gpu_sync = sync;
                        screen.frame_pending = true;
                        screen.shown = Some(keys);
                        // Khung che kín chỉ tính là đã hiện khi màn hình làm mới xong (frame_finish).
                        screen.lock_frame_pending = locking;
                        false
                    }
                    Err(e) => {
                        eprintln!("Không đưa được khung hình lên màn hình: {e:?}");
                        screen.dirty = true;
                        screen.shown = None;
                        true
                    }
                }
            }
            Ok(_) => {
                // Không có gì đổi so với khung đang hiện: nếu đang khoá thì màn hình đã che kín.
                shown_locked = locking;
                screen.shown = Some(keys);
                true
            }
            Err(e) => {
                eprintln!("Lỗi khi vẽ: {e:?}");
                screen.dirty = true;
                screen.shown = None;
                true
            }
        }
    };

    // Số liệu: chỉ vài mốc thời gian vào bộ đệm vòng có sẵn (`domain::stats`).
    let rendered = crate::domain::stats::Rendered {
        started,
        done: Instant::now(),
        import,
        uploaded,
        refresh: frame_time,
        queued,
        direct: planes.0,
        cursor_plane: planes.1,
        elements: element_count,
    };
    let done = rendered.done;
    if queued {
        // Gồm cả phần chép ảnh đầu lần vẽ.
        screen.pacing.record(done.saturating_duration_since(started), done);
    }
    screen.pending_stat = state.stats.rendered(&output.name(), rendered, screen.last_vblank);
    if let (Some(sync), Some(pending)) = (gpu_sync, screen.pending_stat) {
        if sync.is_reached() {
            // GPU đã xong trước cả CPU.
            screen.pacing.record_gpu(Duration::ZERO, done);
            state.stats.gpu_done(pending, Duration::ZERO);
        } else {
            watch_gpu(loop_handle, crtc, pending, done, &sync);
        }
    }

    state.send_frames(&output);
    if shown_locked {
        state.lock_frame_shown(&output);
    }
    if let (true, Some(udev)) = (wait, udev_of(&mut state.backend)) {
        udev.schedule_render(crtc, frame_time);
    }
}
