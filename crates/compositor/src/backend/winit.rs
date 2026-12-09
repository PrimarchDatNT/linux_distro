#![cfg(target_os = "linux")]
//! Backend winit: compositor chạy lồng trong một cửa sổ của desktop Linux đang có, để phát triển
//! và thử mà không phải đăng xuất. Tỉ lệ lấy theo cửa sổ (desktop bên ngoài đặt tỉ lệ 2 thì bên
//! trong cũng 2), trừ khi cấu hình có `scale` hoặc `scale.winit`.

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::winit::{self, WinitEvent};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::winit::window::CursorIcon;
use smithay::utils::{Rectangle, Transform};

use smithay::backend::allocator::dmabuf::Dmabuf;

use crate::state::LoopData;
use crate::render::backend::Backend;
use crate::render::cursor::{PointerLook, dnd_icon_elements};
use crate::render::elements::{CLEAR, Scene};
use crate::domain::input::CursorShape;

/// Chạy lồng: tự vẽ liên tục theo nhịp cửa sổ (`Redraw`), không chụp màn hình, không có TTY.
struct Nested;

impl Backend for Nested {
    fn queue_redraw(&mut self) {}

    fn capture(&mut self, _: &Output, _: &Scene<'_>, _: Option<&PointerLook<'_>>) -> Result<(i32, i32, Vec<u8>), String> {
        Err("chỉ chụp được khi chạy thẳng trên phần cứng".into())
    }

    fn import_dmabuf(&mut self, _: &Dmabuf) -> bool {
        false
    }

    fn change_vt(&mut self, _: i32) {}
}

/// Tên màn hình của backend winit (dùng được trong cấu hình: `scale.winit = 1.5`).
const NAME: &str = "winit";

pub fn init_winit(event_loop: &mut EventLoop<LoopData>, data: &mut LoopData) -> Result<(), Box<dyn std::error::Error>> {
    let state = &mut data.state;
    state.backend = Box::new(Nested);

    let (mut backend, winit) = winit::init::<GlesRenderer>()?;
    let mode = Mode { size: backend.window_size(), refresh: 60_000 };
    let output = Output::new(
        NAME.to_string(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "TRE".into(), model: "winit".into() },
    );
    state.add_output(&output, mode, mode, Transform::Flipped180, backend.window().scale_factor());
    state.outputs_changed();

    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let mut applied_cursor = CursorShape::Default;

    // App mở từ bên trong compositor sẽ kết nối vào socket của nó.
    // An toàn: lúc này chương trình mới chạy một luồng.
    unsafe { std::env::set_var("WAYLAND_DISPLAY", &state.socket_name) };

    event_loop.handle().insert_source(winit, move |event, _, data| {
        let display = &mut data.display_handle;
        let state = &mut data.state;
        match event {
            WinitEvent::Resized { size, scale_factor } => {
                output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
                // Cửa sổ đổi cỡ hoặc chuyển sang màn hình có tỉ lệ khác.
                state.auto_scale.insert(NAME.to_string(), scale_factor);
                let scale = state.preferred_scale(&output);
                if (output.current_scale().fractional_scale() - scale).abs() > 1e-9 {
                    state.set_output_scale(&output, scale);
                } else {
                    state.outputs_changed();
                }
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                if state.cursor != applied_cursor {
                    backend.window().set_cursor(match state.cursor {
                        CursorShape::Default => CursorIcon::Default,
                        CursorShape::ResizeH => CursorIcon::ColResize,
                        CursorShape::ResizeV => CursorIcon::RowResize,
                        CursorShape::Move => CursorIcon::Move,
                        CursorShape::ResizeNwse => CursorIcon::NwseResize,
                        CursorShape::ResizeNesw => CursorIcon::NeswResize,
                    });
                    applied_cursor = state.cursor;
                }
                let size = backend.window_size();
                let damage = Rectangle::from_size(size);
                // Vạch xanh trên khe đang kéo hoặc đang rê chuột, vẽ đè lên cửa sổ.
                let overlay = state.overlay_elements();
                state.prepare_decorations();
                {
                    let (renderer, mut framebuffer) = backend.bind().expect("gắn bộ vẽ");
                    // Con trỏ do cửa sổ chủ vẽ; icon kéo thả thì TRE tự vẽ, trên cùng.
                    let mut elements = match (&state.dnd_icon, state.seat.get_pointer(), state.space.output_geometry(&output)) {
                        (Some(icon), Some(pointer), Some(geo)) => dnd_icon_elements(renderer, icon, pointer.current_location(), &output, geo),
                        _ => Vec::new(),
                    };
                    match state.scene().elements(renderer, &output, overlay) {
                        Ok(scene) => elements.extend(scene),
                        Err(e) => {
                            eprintln!("Không vẽ được: {e}");
                            return;
                        }
                    }
                    damage_tracker.render_output(renderer, &mut framebuffer, 0, &elements, CLEAR).expect("vẽ màn hình");
                }
                backend.submit(Some(&[damage])).expect("đưa khung hình lên");
                if state.lock.awaiting(&output) {
                    state.lock_frame_shown(&output);
                }

                state.send_frames(&output);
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
