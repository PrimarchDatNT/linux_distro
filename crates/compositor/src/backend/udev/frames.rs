#![cfg(target_os = "linux")]
//! Vẽ từng màn hình theo nhịp làm mới: hẹn vẽ khi có thay đổi, vẽ, đưa khung lên (DRM), và khi màn
//! hình hiện xong (vblank) thì báo app (presentation-time) và hẹn khung sau.

use std::time::{Duration, Instant};

use smithay::backend::drm::compositor::{FrameFlags, PrimaryPlaneElement};
use smithay::backend::drm::output::DrmOutput;
use smithay::backend::drm::{DrmDeviceFd, DrmEventMetadata, DrmEventTime};
use smithay::backend::session::Session;
use smithay::backend::renderer::element::{RenderElementStates, default_primary_scanout_output_compare};
use smithay::desktop::utils::{
    OutputPresentationFeedback, surface_presentation_feedback_flags_from_states, surface_primary_scanout_output,
    update_surface_primary_scanout_output,
};
use smithay::desktop::{Space, Window, layer_map_for_output};
use smithay::output::Output;
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::drm::control::{Mode as DrmMode, crtc};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Clock, Monotonic};
use smithay::wayland::compositor::SurfaceData;
use smithay::wayland::presentation::Refresh;

use super::{Allocator, Exporter, Feedback, Udev, udev_of};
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
}

impl Screen {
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

/// Vẽ một màn hình nếu có thay đổi chưa vẽ. Vẽ xong mà khung hình không khác gì khung đang
/// hiện (hoặc lỗi) thì chờ một chu kỳ làm mới rồi mới vẽ tiếp, để app vẽ liên tục mà không đổi
/// gì trên màn hình (cửa sổ bị che…) không kéo compositor chạy vòng vẽ không nghỉ.
pub(super) fn render_screen(state: &mut Comp, crtc: crtc::Handle) {
    let Some(udev) = udev_of(&mut state.backend) else { return };
    // Đang chờ vblank (frame_finish sẽ hẹn lần vẽ sau), không có gì đổi, hoặc đang ở TTY khác
    // (quay về thì queue_redraw vẽ lại cả).
    if !udev.session.is_active() || !udev.screens.get(&crtc).is_some_and(|s| s.dirty && !s.frame_pending) {
        return;
    }
    let started = Instant::now();
    let pointer_pos = state.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
    let overlay = state.overlay_elements();
    state.prepare_decorations();
    let shape = state.cursor;
    let Some(udev) = udev_of(&mut state.backend) else { return };
    let Udev { renderer, screens, cursor, cursor_buffers, .. } = udev;
    let Some(screen) = screens.get_mut(&crtc) else { return };
    screen.dirty = false;
    let output = screen.output.clone();
    let Some(out_geo) = state.space.output_geometry(&output) else { return };
    let frame_time = screen.frame_time();

    let mut elements: Vec<OutputElement> = Vec::new();
    // Con trỏ (vẽ trên cùng).
    let pointer = PointerLook { status: &state.cursor_status, shape, pos: pointer_pos };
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
    let element_count = elements.len();
    // Không đưa được khung lên (khung không đổi gì, hoặc lỗi): chờ một chu kỳ rồi mới vẽ tiếp.
    let wait = match screen.drm.render_frame(renderer, &elements, CLEAR, FrameFlags::DEFAULT) {
        Ok(result) if !result.is_empty => {
            planes = (matches!(result.primary_element, PrimaryPlaneElement::Element(_)), result.cursor_element.is_some());
            let feedback = presentation_feedback(&state.space, &output, &result.states);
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

    // Số liệu: chỉ vài mốc thời gian vào bộ đệm vòng có sẵn (`domain::stats`).
    let rendered = crate::domain::stats::Rendered {
        started,
        done: Instant::now(),
        refresh: frame_time,
        queued,
        direct: planes.0,
        cursor_plane: planes.1,
        elements: element_count,
    };
    if queued {
        screen.pacing.record(rendered.done.saturating_duration_since(started), rendered.done);
    }
    screen.pending_stat = state.stats.rendered(&output.name(), rendered, screen.last_vblank);

    state.send_frames(&output);
    if shown_locked {
        state.lock_frame_shown(&output);
    }
    if let (true, Some(udev)) = (wait, udev_of(&mut state.backend)) {
        udev.schedule_render(crtc, frame_time);
    }
}
