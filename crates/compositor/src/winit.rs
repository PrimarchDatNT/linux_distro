#![cfg(target_os = "linux")]
//! Backend winit: compositor chạy lồng trong một cửa sổ của desktop Linux đang có, để phát triển
//! mà không phải đăng xuất. Sau này thêm backend udev/DRM để chạy thẳng trên phần cứng.

use std::time::Duration;

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::winit::{self, WinitEvent};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::winit::window::CursorIcon;
use smithay::utils::{Rectangle, Transform};

use crate::LoopData;
use crate::state::{Comp, CursorShape};

/// Màu nền giống hình nền của shell (#1b1c1b).
const CLEAR: [f32; 4] = [0.106, 0.110, 0.106, 1.0];

pub fn init_winit(event_loop: &mut EventLoop<LoopData>, data: &mut LoopData) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = &mut data.display_handle;
    let state = &mut data.state;

    let (mut backend, winit) = winit::init::<GlesRenderer>()?;
    let mode = Mode { size: backend.window_size(), refresh: 60_000 };
    let output = Output::new(
        "winit".to_string(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "linux_distro".into(), model: "winit".into() },
    );
    let _global = output.create_global::<Comp>(display_handle);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));
    state.arrange();

    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let mut applied_cursor = CursorShape::Default;

    // App mở từ bên trong compositor sẽ kết nối vào socket của nó.
    // An toàn: lúc này chương trình mới chạy một luồng.
    unsafe { std::env::set_var("WAYLAND_DISPLAY", &state.socket_name) };

    event_loop.handle().insert_source(winit, move |event, _, data| {
        let display = &mut data.display_handle;
        let state = &mut data.state;
        match event {
            WinitEvent::Resized { size, .. } => {
                output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
                // Màn hình đổi cỡ: xếp lại thanh bar (báo bề rộng mới) rồi xếp lại cửa sổ.
                smithay::desktop::layer_map_for_output(&output).arrange();
                state.arrange();
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                if state.cursor != applied_cursor {
                    backend.window().set_cursor(match state.cursor {
                        CursorShape::Default => CursorIcon::Default,
                        CursorShape::ResizeH => CursorIcon::ColResize,
                        CursorShape::ResizeV => CursorIcon::RowResize,
                    });
                    applied_cursor = state.cursor;
                }
                let size = backend.window_size();
                let damage = Rectangle::from_size(size);
                // Vạch xanh trên khe đang kéo hoặc đang rê chuột, vẽ đè lên cửa sổ.
                let overlay = state.overlay_elements();
                {
                    let (renderer, mut framebuffer) = backend.bind().expect("gắn bộ vẽ");
                    smithay::desktop::space::render_output::<_, SolidColorRenderElement, _, _>(
                        &output,
                        renderer,
                        &mut framebuffer,
                        1.0,
                        0,
                        [&state.space],
                        &overlay,
                        &mut damage_tracker,
                        CLEAR,
                    )
                    .expect("vẽ màn hình");
                }
                backend.submit(Some(&[damage])).expect("đưa khung hình lên");

                state.space.elements().for_each(|window| {
                    window.send_frame(&output, state.start_time.elapsed(), Some(Duration::ZERO), |_, _| {
                        Some(output.clone())
                    })
                });
                state.space.refresh();
                state.popups.cleanup();
                let _ = display.flush_clients();
                backend.window().request_redraw();
            }
            WinitEvent::CloseRequested => state.loop_signal.stop(),
            _ => {}
        }
    })?;

    Ok(())
}
