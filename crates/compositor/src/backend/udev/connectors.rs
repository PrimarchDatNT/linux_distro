#![cfg(target_os = "linux")]
//! Cắm, rút màn hình: dò các cổng của GPU, dựng màn hình mới (chọn chế độ hiển thị theo cấu hình,
//! đoán tỉ lệ), bỏ màn hình đã rút.

use std::time::Duration;

use smithay::backend::drm::output::DrmOutputRenderElements;
use smithay::output::{Mode as WlMode, Output, PhysicalProperties};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::{ModeFlags, ModeTypeFlags, connector, crtc};
use smithay::utils::Transform;
use smithay_drm_extras::drm_scanner::DrmScanEvent;

use super::frames::Screen;
use super::udev_of;
use crate::domain::config::{ModeChoice, ModeInfo, guess_scale, pick_mode};
use crate::render::elements::OutputElement;
use crate::state::Comp;

/// Dò lại các cổng màn hình: dựng màn hình mới cắm vào, bỏ màn hình đã rút.
/// Dò lại các cổng màn hình: dựng màn hình mới cắm vào, bỏ màn hình đã rút.
pub fn scan_connectors(state: &mut Comp) {
    let Some(udev) = udev_of(&mut state.backend) else { return };
    let events: Vec<DrmScanEvent> = match udev.scanner.scan_connectors(udev.manager.device()) {
        Ok(result) => result.into_iter().collect(),
        Err(e) => {
            eprintln!("Không dò được cổng màn hình: {e}");
            return;
        }
    };
    for event in events {
        match event {
            DrmScanEvent::Connected { connector, crtc: Some(crtc) } => connector_connected(state, connector, crtc),
            DrmScanEvent::Disconnected { crtc: Some(crtc), .. } => connector_disconnected(state, crtc),
            _ => {}
        }
    }
    state.outputs_changed();
}

fn connector_connected(state: &mut Comp, connector: connector::Info, crtc: crtc::Handle) {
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
    let choice = state.config.mode_for(&name);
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
    // Tỉ lệ: trong cấu hình, không có thì đoán theo cỡ và độ phân giải màn hình.
    let guess = guess_scale((phys_w as i32, phys_h as i32), (wl_mode.size.w, wl_mode.size.h));
    let (global, scale) = state.add_output(&output, wl_mode, WlMode::from(modes[preferred]), Transform::Normal, guess);

    let Some(udev) = udev_of(&mut state.backend) else { return };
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
        state.space.unmap_output(&output);
        state.display_handle.remove_global::<Comp>(global);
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
    udev.schedule_render(crtc, Duration::ZERO);
}

fn connector_disconnected(state: &mut Comp, crtc: crtc::Handle) {
    let Some(screen) = udev_of(&mut state.backend).and_then(|u| u.screens.remove(&crtc)) else { return };
    eprintln!("Màn hình {} đã rút.", screen.output.name());
    state.space.unmap_output(&screen.output);
    state.display_handle.remove_global::<Comp>(screen.global);
}
