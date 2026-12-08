#![cfg(target_os = "linux")]
//! Cắm, rút màn hình: dò các cổng của GPU, dựng màn hình mới (chọn chế độ hiển thị theo cấu hình,
//! như KDE, hay để TV không cắt mép; đoán tỉ lệ), bỏ màn hình đã rút.

use std::time::Duration;

use smithay::backend::drm::output::DrmOutputRenderElements;
use smithay::backend::renderer::ImportDma;
use smithay::output::{Mode as WlMode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::drm::Device as _;
use smithay::reexports::drm::control::Device as ControlDevice;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::drm::control::{Mode as DrmMode, ModeFlags, ModeTypeFlags, connector, crtc};
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::utils::Transform;
use smithay_drm_extras::drm_scanner::DrmScanEvent;

use super::frames::{Screen, ScreenFeedback};
use super::udev_of;
use crate::domain::config::{ModeChoice, ModeInfo, guess_scale, pick_mode};
use crate::domain::displays::{self, Identity, Known};
use crate::domain::font_settings::Subpixels;
use crate::domain::{kde_outputs, tv};
use crate::render::elements::OutputElement;
use crate::state::Comp;

/// Nhớ cách xếp điểm con của màn hình đầu tiên dựng được: KDE chưa đặt thiết lập chữ thì chữ của cả
/// phiên khử răng cưa theo màn này (`app::session::apply_text_settings`).
fn remember_subpixels(state: &mut Comp, subpixel: Subpixel, name: &str) {
    if state.screen_subpixels.is_some() {
        return;
    }
    let layout = match subpixel {
        Subpixel::HorizontalRgb => Subpixels::HorizontalRgb,
        Subpixel::HorizontalBgr => Subpixels::HorizontalBgr,
        Subpixel::VerticalRgb => Subpixels::VerticalRgb,
        Subpixel::VerticalBgr => Subpixels::VerticalBgr,
        _ => Subpixels::Unknown,
    };
    eprintln!("Màn hình {name} xếp điểm con {subpixel:?}.");
    state.screen_subpixels = Some(layout);
}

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
            DrmScanEvent::Disconnected { crtc: Some(crtc), .. } => connector_lost(state, crtc),
            _ => {}
        }
    }
    state.outputs_changed();
}

fn connector_connected(state: &mut Comp, connector: connector::Info, crtc: crtc::Handle) {
    let name = format!("{}-{}", connector.interface().as_str(), connector.interface_id());
    let modes = connector.modes();
    let infos: Vec<ModeInfo> = modes.iter().map(mode_info).collect();
    // Màn hình là ai (EDID), và những gì đã biết về nó: TRE đã nhớ (`tre --output`), KDE đã lưu,
    // TV có cắt mép không. Chế độ chọn theo `displays::initial_mode`.
    let edid = udev_of(&mut state.backend).and_then(|u| read_edid(u.manager.device(), connector.handle()));
    let identity = edid.as_deref().map_or_else(Identity::default, |edid| identify(edid, &name));
    if replugged(state, &name, crtc, &identity, modes) {
        return;
    }
    eprintln!("Màn hình {name} có các chế độ (* là chế độ màn hình đề nghị): {}", mode_list(&infos));
    if let Some(cap) = identity.known.tv {
        eprintln!("Màn hình {name} (TV): chế độ IT {:?}, chế độ CE {:?}", cap.it, cap.ce);
    }
    let (choice, source) = displays::initial_mode(&infos, state.config.configured_mode(&name), &identity.known);
    let picked = pick_mode(&infos, choice).or_else(|| {
        eprintln!("Màn hình {name} không có chế độ {choice:?} ({source}), dùng chế độ tự chọn.");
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
    let subpixel: Subpixel = connector.subpixel().into();
    remember_subpixels(state, subpixel, &name);
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (phys_w as i32, phys_h as i32).into(),
            subpixel,
            make: edid.as_deref().and_then(displays::maker).unwrap_or_else(|| "Unknown".into()),
            // Không để chuỗi lạ từ EDID tới wayland-server (byte 0 làm nó panic, cả phiên sập).
            model: Some(displays::wayland_text(&identity.label)).filter(|l| !l.is_empty()).unwrap_or_else(|| "Unknown".into()),
        },
    );
    // Tỉ lệ: trong cấu hình (`Comp::preferred_scale`), không có thì TRE đã nhớ, rồi KDE đã lưu, không
    // có nữa thì đoán theo cỡ và độ phân giải màn hình.
    let known = &identity.known;
    let guess = known
        .saved
        .as_ref()
        .and_then(|s| s.scale)
        .or(known.kde_scale)
        .unwrap_or_else(|| guess_scale((phys_w as i32, phys_h as i32), (wl_mode.size.w, wl_mode.size.h)));
    let label = identity.label.clone();
    output.user_data().insert_if_missing(|| identity);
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
        retire_global(state, global);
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
        "Màn hình {name}{}: {}, {phys_w}×{phys_h} mm, tỉ lệ {scale} (tự đoán {guess}); chế độ {choice:?} ({source}), có {} Hz",
        if label.is_empty() { String::new() } else { format!(" ({label})") },
        hz(&wl_mode),
        rates.join(" / ")
    );
    let mut screen = Screen::new(output, global, drm, modes.to_vec());
    screen.feedback = ScreenFeedback::new(&screen.drm, udev.render_node.dev_id(), &udev.renderer.dmabuf_formats());
    if screen.feedback.is_none() {
        eprintln!("Màn hình {name}: không dựng được dmabuf feedback, video toàn màn hình vẫn qua bước dựng cảnh.");
    }
    udev.screens.insert(crtc, screen);
    // Night Light đang bật: màn hình mới cũng ngả vàng (bảng gamma mặc định của card là màu gốc).
    udev.reapply_gamma(crtc);
    udev.schedule_render(crtc, Duration::ZERO);
}

/// Cổng báo rút mà trong chừng này thời gian cắm lại đúng màn hình đó thì coi như chưa rút. Màn hình
/// mini, TV hay tự ngắt tín hiệu cắm (HPD) chừng 0,25 giây một lần sau khi nhận hình (khoảng nửa phút
/// sau lúc đăng nhập). Bỏ màn hình ngay thì nó tắt, app mất màn hình rồi có lại, và phải đặt lại chế độ
/// hiển thị: màn hình đen vài giây.
const UNPLUG_GRACE: Duration = Duration::from_millis(1500);

/// Cổng của màn hình ở `crtc` báo rút: chưa bỏ ngay mà chờ [`UNPLUG_GRACE`] (card vẫn phát khung
/// cuối, khung mới chờ tới khi cắm lại); hết giờ mà chưa cắm lại thì mới bỏ.
fn connector_lost(state: &mut Comp, crtc: crtc::Handle) {
    let Some(name) = udev_of(&mut state.backend).and_then(|u| u.screens.get(&crtc)).filter(|s| s.unplugged.is_none()).map(|s| s.output.name()) else { return };
    let timer = Timer::from_duration(UNPLUG_GRACE);
    let res = state.loop_handle.insert_source(timer, move |_, _, data| {
        let still = udev_of(&mut data.state.backend).and_then(|u| u.screens.get_mut(&crtc)).is_some_and(|s| s.unplugged.take().is_some());
        if still {
            connector_disconnected(&mut data.state, crtc);
            data.state.outputs_changed();
        }
        TimeoutAction::Drop
    });
    match res {
        Ok(token) => {
            eprintln!("Màn hình {name} báo rút: chờ {} giây xem có cắm lại không.", UNPLUG_GRACE.as_secs_f32());
            if let Some(screen) = udev_of(&mut state.backend).and_then(|u| u.screens.get_mut(&crtc)) {
                screen.unplugged = Some(token);
            }
        }
        Err(_) => connector_disconnected(state, crtc),
    }
}

/// Cổng `name` cắm lại khi màn hình cũ của nó còn đang chờ bỏ ([`connector_lost`]). Đúng màn hình đó
/// (cùng EDID, cùng các chế độ), cùng `crtc`: giữ nguyên, trả về `true`. Khác: bỏ hẳn màn hình cũ để
/// dựng lại như mới cắm.
fn replugged(state: &mut Comp, name: &str, crtc: crtc::Handle, identity: &Identity, modes: &[DrmMode]) -> bool {
    let Some(udev) = udev_of(&mut state.backend) else { return false };
    // (crtc cũ, hẹn giờ bỏ, có phải đúng màn hình đó không)
    let waiting: Vec<_> = udev
        .screens
        .iter_mut()
        .filter(|(_, s)| s.unplugged.is_some() && s.output.name() == name)
        .map(|(&old, s)| {
            let same_screen = old == crtc
                && s.modes == modes
                && s.output.user_data().get::<Identity>().is_some_and(|i| i.identifier == identity.identifier && i.label == identity.label);
            (old, s.unplugged.take(), same_screen)
        })
        .collect();
    let mut kept = false;
    for (old, token, same_screen) in waiting {
        if let Some(token) = token {
            state.loop_handle.remove(token);
        }
        if same_screen {
            eprintln!("Màn hình {name} cắm lại ngay (tín hiệu cắm chập chờn): giữ nguyên.");
            if let Some(udev) = udev_of(&mut state.backend) {
                udev.schedule_render(old, Duration::ZERO);
            }
            kept = true;
        } else {
            connector_disconnected(state, old);
        }
    }
    kept
}

fn connector_disconnected(state: &mut Comp, crtc: crtc::Handle) {
    let Some(screen) = udev_of(&mut state.backend).and_then(|u| u.screens.remove(&crtc)) else { return };
    if let Some(token) = screen.unplugged {
        state.loop_handle.remove(token);
    }
    eprintln!("Màn hình {} đã rút.", screen.output.name());
    // Thanh bar và các bề mặt layer-shell khác trên màn hình này chuyển sang màn hình còn lại (hay
    // chờ màn hình cắm vào sau), không thì chúng mất theo màn hình (`Comp::outputs_changed`).
    state.orphan_layers_of(&screen.output);
    state.space.unmap_output(&screen.output);
    retire_global(state, screen.global);
}

/// Giữ global `wl_output` của màn hình vừa mất thêm chừng này sau khi đã báo app (xem `retire_global`).
const GLOBAL_GRACE: Duration = Duration::from_secs(10);

/// Bỏ global `wl_output` của một màn hình đã rút (hay dựng không thành). Không xoá ngay: báo app trước
/// (`disable_global`: app nhận global_remove, app mới không thấy nữa), vài giây sau mới xoá hẳn, như
/// wayland-server khuyên. Xoá ngay thì app đang gắn vào màn hình đó đúng lúc ấy (chưa nhận
/// global_remove) bị báo "Invalid binding of wl_output" và mất kết nối: cổng HDMI chập chờn (rút
/// rồi cắm lại trong vài giây) từng làm fcitx5 và xwayland-satellite văng khỏi phiên.
fn retire_global(state: &mut Comp, global: GlobalId) {
    state.display_handle.disable_global::<Comp>(global.clone());
    let display = state.display_handle.clone();
    let res = state.loop_handle.insert_source(Timer::from_duration(GLOBAL_GRACE), move |_, _, _| {
        display.remove_global::<Comp>(global.clone());
        TimeoutAction::Drop
    });
    if res.is_err() {
        eprintln!("Không hẹn được giờ xoá global của màn hình đã rút (global giữ tới hết phiên).");
    }
}

/// Màn hình có EDID `edid`, đang cắm vào cổng `connector`: mã nhận dạng, tên, và những gì TRE, KDE
/// đã lưu cho nó.
fn identify(edid: &[u8], connector: &str) -> Identity {
    let identifier = displays::edid_identifier(edid);
    let kde = kde_outputs::load_for(edid, connector);
    let saved = identifier.as_ref().and_then(|id| displays::load_saved().into_iter().find(|s| &s.identifier == id));
    Identity {
        identifier,
        label: displays::product_name(edid).unwrap_or_default(),
        known: Known {
            saved,
            kde_mode: kde.as_ref().and_then(|k| k.mode),
            kde_scale: kde.as_ref().and_then(|k| k.scale),
            tv: tv::video_capability(edid),
        },
    }
}

/// Những gì cần để chọn một chế độ DRM (`domain::config::pick_mode`).
pub(super) fn mode_info(m: &smithay::reexports::drm::control::Mode) -> ModeInfo {
    ModeInfo {
        width: m.size().0,
        height: m.size().1,
        refresh: WlMode::from(*m).refresh,
        preferred: m.mode_type().contains(ModeTypeFlags::PREFERRED),
        interlaced: m.flags().contains(ModeFlags::INTERLACE),
    }
}

/// EDID của màn hình đang cắm vào cổng `conn` (thuộc tính `EDID` của DRM).
fn read_edid(device: &impl ControlDevice, conn: connector::Handle) -> Option<Vec<u8>> {
    let props = device.get_properties(conn).ok()?;
    let (handles, values) = props.as_props_and_values();
    let i = handles.iter().position(|h| device.get_property(*h).is_ok_and(|p| p.name().to_bytes() == b"EDID"))?;
    let blob = values[i];
    if blob == 0 {
        return None;
    }
    device.get_property_blob(blob).ok()
}

/// Các chế độ của màn hình, gọn trên một dòng: `2560x1440@100*/75/60, 1920x1080@60…`.
fn mode_list(modes: &[ModeInfo]) -> String {
    let mut sizes: Vec<(u16, u16)> = Vec::new();
    for m in modes {
        if !sizes.contains(&(m.width, m.height)) {
            sizes.push((m.width, m.height));
        }
    }
    sizes
        .iter()
        .map(|&(w, h)| {
            let rates: Vec<String> = modes
                .iter()
                .filter(|m| (m.width, m.height) == (w, h))
                .map(|m| format!("{:.0}{}{}", m.refresh as f64 / 1000.0, if m.interlaced { "i" } else { "" }, if m.preferred { "*" } else { "" }))
                .collect();
            format!("{w}x{h}@{}", rates.join("/"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use smithay::backend::drm::DrmDeviceFd;
    use smithay::reexports::drm::control::connector::State;
    use smithay::utils::DeviceFd;

    use super::*;

    /// Đọc EDID của màn hình đang cắm qua DRM rồi tạo mã nhận dạng như KWin. Cần GPU và màn hình
    /// thật: `cargo test -p compositor -- --ignored edid`.
    #[test]
    #[ignore]
    fn edid_of_connected_screens() {
        let card = std::fs::read_dir("/dev/dri").unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("card")).expect("có card");
        let file = std::fs::OpenOptions::new().read(true).write(true).open(card).expect("mở card");
        let fd = DrmDeviceFd::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)));
        let res = fd.resource_handles().expect("đọc tài nguyên DRM");
        let mut found = 0;
        for conn in res.connectors() {
            let info = fd.get_connector(*conn, false).unwrap();
            if info.state() != State::Connected {
                continue;
            }
            let edid = read_edid(&fd, *conn).expect("màn hình đang cắm có EDID");
            let id = kde_outputs::edid_identifier(&edid).expect("EDID hợp lệ");
            eprintln!("{}-{}: {id}", info.interface().as_str(), info.interface_id());
            found += 1;
        }
        assert!(found > 0, "không có màn hình nào đang cắm");
    }
}
