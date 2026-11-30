#![cfg(target_os = "linux")]
//! Những gì vẽ lên một màn hình, dùng chung cho hai backend (winit và phần cứng).

use std::time::Duration;

use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::space::{Space, SpaceRenderElements, space_render_elements};
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::desktop::{Window, layer_map_for_output};
use smithay::output::Output;
use smithay::utils::{Point, Scale};

use crate::lock::Lock;
use crate::state::Comp;

smithay::backend::renderer::element::render_elements! {
    /// Mọi thứ vẽ lên một màn hình: cửa sổ và thanh bar, con trỏ, vạch trên khe, màn khoá.
    pub OutputElement<=GlesRenderer>;
    Space = SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Pointer = MemoryRenderBufferRenderElement<GlesRenderer>,
    Surface = WaylandSurfaceRenderElement<GlesRenderer>,
    Solid = SolidColorRenderElement,
}

/// Màu nền giống hình nền của shell (#1b1c1b). Lúc khoá mà chương trình khoá chưa kịp vẽ (hoặc đã
/// chết) thì màn hình chỉ có màu này.
pub const CLEAR: [f32; 4] = [0.106, 0.110, 0.106, 1.0];

/// Phần cảnh của màn hình `output` (chưa có con trỏ). Đang khoá thì chỉ có bề mặt của chương
/// trình khoá; còn lại là vạch trên khe (`overlay`), cửa sổ và thanh bar.
pub fn scene_elements(
    renderer: &mut GlesRenderer,
    output: &Output,
    space: &Space<Window>,
    lock: &Lock,
    overlay: Vec<SolidColorRenderElement>,
) -> Result<Vec<OutputElement>, String> {
    let mut elements = Vec::new();
    if lock.active() {
        if let Some(surface) = lock.surface_on(output) {
            let scale = Scale::from(output.current_scale().fractional_scale());
            let surface_elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
                renderer,
                surface.wl_surface(),
                Point::from((0, 0)),
                scale,
                1.0,
                Kind::Unspecified,
            );
            elements.extend(surface_elements.into_iter().map(OutputElement::Surface));
        }
        return Ok(elements);
    }
    elements.extend(overlay.into_iter().map(OutputElement::Solid));
    let space = space_render_elements::<_, Window, _>(renderer, [space], output, 1.0)
        .map_err(|e| format!("màn hình {} chưa có chế độ hiển thị: {e:?}", output.name()))?;
    elements.extend(space.into_iter().map(OutputElement::Space));
    Ok(elements)
}

impl Comp {
    /// Báo các app đang hiện trên `output` được vẽ khung tiếp theo. Đang khoá thì chỉ báo cho
    /// chương trình khoá.
    pub fn send_frames(&self, output: &Output) {
        let now = self.start_time.elapsed();
        let primary = |_: &_, _: &_| Some(output.clone());
        if self.lock.active() {
            if let Some(surface) = self.lock.surface_on(output) {
                send_frames_surface_tree(surface.wl_surface(), output, now, Some(Duration::ZERO), primary);
            }
            return;
        }
        for window in self.space.elements() {
            window.send_frame(output, now, Some(Duration::ZERO), primary);
        }
        for layer in layer_map_for_output(output).layers() {
            layer.send_frame(output, now, Some(Duration::ZERO), primary);
        }
    }
}
