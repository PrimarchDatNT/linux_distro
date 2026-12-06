#![cfg(target_os = "linux")]
//! Những gì vẽ lên một màn hình, dùng chung cho hai backend (winit và phần cứng).
//!
//! Tự ghép cảnh thay vì dùng `space_render_elements` của Smithay, để chen thanh tiêu đề và viền
//! của cửa sổ tự do vào đúng chỗ trong thứ tự chồng: ngay dưới cửa sổ của nó, trên các cửa sổ
//! nằm dưới. Thứ tự (trên cùng trước): vạch trên khe, lớp layer-shell Overlay/Top (thanh bar),
//! các cửa sổ kèm thanh tiêu đề, lớp Bottom/Background.

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree};
use smithay::backend::renderer::element::{AsRenderElements, Kind};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::space::Space;
use smithay::desktop::{LayerSurface, Window, layer_map_for_output};
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle, Scale};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::render::decorations::{DecoCache, DecoFrame, SnapPreview, TileRing};
use crate::ui::titlebar::TITLE_H;
use crate::state::lock::Lock;

smithay::backend::renderer::element::render_elements! {
    /// Mọi thứ vẽ lên một màn hình: bề mặt của app (cửa sổ, thanh bar, màn khoá, con trỏ của app),
    /// ảnh trong bộ nhớ (con trỏ theo theme, thanh tiêu đề), khối màu (vạch trên khe, viền).
    pub OutputElement<=GlesRenderer>;
    Memory = MemoryRenderBufferRenderElement<GlesRenderer>,
    Surface = WaylandSurfaceRenderElement<GlesRenderer>,
    Solid = SolidColorRenderElement,
}

/// Màu nền giống hình nền của distro (#1b1c1b). Lúc khoá mà chương trình khoá chưa kịp vẽ (hoặc đã
/// chết) thì màn hình chỉ có màu này.
pub const CLEAR: [f32; 4] = [0.106, 0.110, 0.106, 1.0];

/// Cảnh để vẽ: những gì của `Comp` cần cho một khung hình (cửa sổ, màn khoá, thanh tiêu đề).
pub struct Scene<'a> {
    pub space: &'a Space<Window>,
    pub lock: &'a Lock,
    pub decor: &'a DecoCache,
    /// Đang có cửa sổ toàn màn hình: ẩn thanh bar.
    pub hide_bar: bool,
}

impl Scene<'_> {
    /// Phần cảnh của màn hình `output` (chưa có con trỏ), có thêm `overlay` (vạch trên khe) trên
    /// cùng. Đang khoá thì chỉ có bề mặt của chương trình khoá.
    pub fn elements(&self, renderer: &mut GlesRenderer, output: &Output, overlay: Vec<SolidColorRenderElement>) -> Result<Vec<OutputElement>, String> {
        scene_elements(renderer, output, self.space, self.lock, overlay, self.decor, self.hide_bar)
    }
}

fn scene_elements(
    renderer: &mut GlesRenderer,
    output: &Output,
    space: &Space<Window>,
    lock: &Lock,
    overlay: Vec<SolidColorRenderElement>,
    decor: &DecoCache,
    hide_bar: bool,
) -> Result<Vec<OutputElement>, String> {
    let scale = output.current_scale().fractional_scale();
    let mut elements = Vec::new();
    if lock.active() {
        if let Some(surface) = lock.surface_on(output) {
            let surface_elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
                renderer,
                surface.wl_surface(),
                Point::from((0, 0)),
                Scale::from(scale),
                1.0,
                Kind::Unspecified,
            );
            elements.extend(surface_elements.into_iter().map(OutputElement::Surface));
        }
        return Ok(elements);
    }
    let out = space
        .output_geometry(output)
        .ok_or_else(|| format!("màn hình {} chưa có chế độ hiển thị", output.name()))?;
    elements.extend(overlay.into_iter().map(OutputElement::Solid));

    let layers = layer_map_for_output(output);
    let (lower, upper): (Vec<&LayerSurface>, Vec<&LayerSurface>) =
        layers.layers().rev().partition(|l| matches!(l.layer(), Layer::Background | Layer::Bottom));
    let layer_elements = |renderer: &mut GlesRenderer, list: Vec<&LayerSurface>, elements: &mut Vec<OutputElement>| {
        for layer in list.into_iter().filter(|l| !hidden_layer(l, hide_bar)) {
            let Some(geo) = layers.layer_geometry(layer) else { continue };
            let els: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                layer.render_elements(renderer, geo.loc.to_physical_precise_round(scale), Scale::from(scale), 1.0);
            elements.extend(els.into_iter().map(OutputElement::Surface));
        }
    };
    layer_elements(renderer, upper, &mut elements);

    // Chỗ thả khi kéo một ô ở Desktop 2: trên mọi cửa sổ (cửa sổ đang kéo đứng yên trong ô của nó).
    elements.extend(preview_elements(&decor.drop, out.loc, scale));
    for (i, window) in space.elements().rev().enumerate() {
        // Khung xem trước khi kéo chạm mép: ngay dưới cửa sổ trên cùng (cửa sổ đang kéo).
        if i == 1 {
            elements.extend(preview_elements(&decor.preview, out.loc, scale));
        }
        let (Some(loc), Some(bbox)) = (space.element_location(window), space.element_bbox(window)) else { continue };
        let deco = decor.frame_for(window);
        let reach = deco.map_or(bbox, |d| bbox.merge(d.frame));
        if !reach.overlaps(out) {
            continue;
        }
        let origin = loc - window.geometry().loc - out.loc;
        // Viền ô đang chọn (Desktop 2): đè lên mép trong của cửa sổ, dưới các cửa sổ nổi phía trên.
        if let Some(ring) = decor.ring_for(window) {
            elements.extend(ring_elements(ring, out.loc, scale));
        }
        let els: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            window.render_elements(renderer, origin.to_physical_precise_round(scale), Scale::from(scale), 1.0);
        elements.extend(els.into_iter().map(OutputElement::Surface));
        if let Some(d) = deco {
            elements.extend(deco_elements(renderer, d, out.loc, scale));
        }
    }

    if space.elements().len() < 2 {
        elements.extend(preview_elements(&decor.preview, out.loc, scale));
    }
    layer_elements(renderer, lower, &mut elements);
    Ok(elements)
}

/// Bề mặt layer-shell bị ẩn: thanh bar (namespace `bar`) khi có cửa sổ toàn màn hình
/// (`hide_bar`). Menu ứng dụng, trung tâm điều khiển, bảng âm lượng (lớp Overlay) vẫn hiện.
pub fn hidden_layer(layer: &LayerSurface, hide_bar: bool) -> bool {
    hide_bar && layer.namespace() == "bar"
}

/// Viền màu nhấn mảnh quanh ô đang chọn ở Desktop 2.
fn ring_elements(ring: &TileRing, out_loc: Point<i32, Logical>, scale: f64) -> Vec<OutputElement> {
    ring.ids
        .iter()
        .zip(ring.edges(out_loc, scale))
        .filter(|(_, rect)| !rect.is_empty())
        .map(|(id, rect)| {
            OutputElement::Solid(SolidColorRenderElement::new(id.clone(), rect, ring.commit, ring.color, Kind::Unspecified))
        })
        .collect()
}

/// Khung xem trước ô sẽ xếp vào: viền xanh, nền xanh mờ.
fn preview_elements(p: &SnapPreview, out_loc: Point<i32, Logical>, scale: f64) -> Vec<OutputElement> {
    let Some((fill, lines)) = p.rects() else { return Vec::new() };
    let solid = |buffer, rect: Rectangle<i32, Logical>| {
        let at = (rect.loc - out_loc).to_physical_precise_round(scale);
        OutputElement::Solid(SolidColorRenderElement::from_buffer(buffer, at, scale, 1.0, Kind::Unspecified))
    };
    let mut elements: Vec<OutputElement> = p.lines.iter().zip(lines).map(|(b, r)| solid(b, r)).collect();
    elements.push(solid(&p.fill, fill));
    elements
}

/// Thanh tiêu đề và viền của một cửa sổ, `out_loc` là góc màn hình.
fn deco_elements(renderer: &mut GlesRenderer, d: &DecoFrame, out_loc: Point<i32, Logical>, scale: f64) -> Vec<OutputElement> {
    let mut elements = Vec::new();
    if let Some((buffer, (w, h))) = &d.title {
        let at = (d.frame.loc - out_loc).to_physical_precise_round::<f64, i32>(scale).to_f64();
        // Ảnh đã vẽ đúng số pixel thật; giãn đúng bằng cỡ logic của thanh tiêu đề.
        let src = Rectangle::<f64, Logical>::from_size((*w as f64, *h as f64).into());
        let size = (d.frame.size.w, TITLE_H).into();
        match MemoryRenderBufferRenderElement::from_buffer(renderer, at, buffer, None, Some(src), Some(size), Kind::Unspecified) {
            Ok(el) => elements.push(OutputElement::Memory(el)),
            Err(e) => eprintln!("Không vẽ được thanh tiêu đề: {e:?}"),
        }
    }
    if !d.maximized {
        for (buffer, rect) in d.borders.iter().zip(d.border_rects()) {
            let at = (rect.loc - out_loc).to_physical_precise_round(scale);
            elements.push(OutputElement::Solid(SolidColorRenderElement::from_buffer(buffer, at, scale, 1.0, Kind::Unspecified)));
        }
    }
    elements
}

