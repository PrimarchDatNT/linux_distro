#![cfg(target_os = "linux")]
//! Vẽ một màn hình vào ảnh ẩn trên GPU rồi đọc điểm ảnh ra (chụp màn hình cho Spectacle).

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::output::Output;
use smithay::utils::{Buffer as BufferCoord, Rectangle, Scale, Size, Transform};

use super::Udev;
use crate::render::cursor::{PointerLook, cursor_elements};
use crate::render::elements::{CLEAR, OutputElement, Scene};

/// Vẽ `elements` vào một ảnh ẩn `w×h` pixel thật rồi đọc điểm ảnh ra: mỗi điểm ảnh 4 byte R, G,
/// B, A, dòng trên cùng trước.
///
/// Không đảo dòng: Smithay vẽ vào texture theo chiều của ảnh (dòng trên cùng ở đầu bộ nhớ), nên
/// `glReadPixels` trả về đúng thứ tự. `TextureMapping::flipped()` của GLES luôn là `true` (đúng khi
/// đọc thẳng từ màn hình), không dùng được ở đây; test `offscreen_readback_is_upright` kiểm tra.
pub fn render_to_pixels(
    renderer: &mut GlesRenderer,
    elements: &[OutputElement],
    (w, h): (i32, i32),
    scale: Scale<f64>,
) -> Result<Vec<u8>, String> {
    let size = Size::<i32, BufferCoord>::from((w, h));
    let err = |what: &str, e: &dyn std::fmt::Debug| format!("{what}: {e:?}");
    let mut texture: GlesTexture =
        renderer.create_buffer(Fourcc::Abgr8888, size).map_err(|e| err("không tạo được ảnh ẩn", &e))?;
    let mut target = renderer.bind(&mut texture).map_err(|e| err("không vẽ được vào ảnh ẩn", &e))?;
    let mut tracker = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    tracker.render_output(renderer, &mut target, 0, elements, CLEAR).map_err(|e| err("không vẽ được cảnh", &e))?;
    let mapping = renderer
        .copy_framebuffer(&target, Rectangle::from_size(size), Fourcc::Abgr8888)
        .map_err(|e| err("không đọc được điểm ảnh", &e))?;
    let data = renderer.map_texture(&mapping).map_err(|e| err("không đọc được điểm ảnh", &e))?;
    let len = w as usize * 4 * h as usize;
    if data.len() < len {
        return Err(format!("ảnh đọc ra thiếu dữ liệu ({} byte, cần {len})", data.len()));
    }
    Ok(data[..len].to_vec())
}

impl Udev {
    /// Vẽ màn hình `output` (cảnh `scene`, kèm con trỏ `pointer` nếu có) vào một ảnh ẩn rồi đọc ra:
    /// rộng × cao pixel thật, mỗi điểm ảnh 4 byte R, G, B, A, dòng trên cùng trước.
    pub(super) fn capture_output(&mut self, output: &Output, scene: &Scene<'_>, pointer: Option<&PointerLook<'_>>) -> Result<(i32, i32, Vec<u8>), String> {
        let out_geo = scene.space.output_geometry(output).ok_or("màn hình chưa sẵn sàng")?;
        let mode = output.current_mode().ok_or("màn hình chưa có chế độ hiển thị")?;
        let (w, h) = (mode.size.w, mode.size.h);
        let scale = Scale::from(output.current_scale().fractional_scale());
        let Udev { renderer, cursor, cursor_buffers, .. } = self;
        let mut elements: Vec<OutputElement> = Vec::new();
        if let Some(pointer) = pointer {
            elements.extend(cursor_elements(renderer, cursor, cursor_buffers, pointer, output, out_geo));
        }
        elements.extend(scene.elements(renderer, output, Vec::new())?);
        let pixels = render_to_pixels(renderer, &elements, (w, h), scale)?;
        Ok((w, h, pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::allocator::gbm::GbmDevice;
    use smithay::backend::drm::DrmDeviceFd;
    use smithay::backend::egl::{EGLContext, EGLDisplay};
    use smithay::backend::renderer::element::{Id, Kind};
    use smithay::utils::DeviceFd;
    use smithay::backend::renderer::element::solid::SolidColorRenderElement;
    use smithay::backend::renderer::utils::CommitCounter;

    /// Vẽ nửa trên màu đỏ vào ảnh ẩn trên GPU thật rồi đọc ra: dòng đầu phải đỏ (ảnh không bị lật).
    /// Cần GPU (`/dev/dri/renderD128`): `cargo test -p compositor -- --ignored offscreen`.
    #[test]
    #[ignore]
    fn offscreen_readback_is_upright() {
        let file = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/renderD128").expect("mở GPU");
        let fd = DrmDeviceFd::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)));
        let gbm = GbmDevice::new(fd).expect("gbm");
        let display = unsafe { EGLDisplay::new(gbm).expect("egl display") };
        let context = EGLContext::new(&display).expect("egl context");
        let mut renderer = unsafe { GlesRenderer::new(context).expect("gles") };
        let (w, h) = (8, 6);
        let red = SolidColorRenderElement::new(
            Id::new(),
            Rectangle::new((0, 0).into(), (w, h / 2).into()),
            CommitCounter::default(),
            [1.0, 0.0, 0.0, 1.0],
            Kind::Unspecified,
        );
        let px = render_to_pixels(&mut renderer, &[OutputElement::Solid(red)], (w, h), Scale::from(1.0)).expect("vẽ");
        let at = |x: i32, y: i32| {
            let i = ((y * w + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2]]
        };
        assert_eq!(at(0, 0), [255, 0, 0], "dòng trên cùng phải đỏ");
        assert_eq!(at(w - 1, h / 2 - 1), [255, 0, 0]);
        assert_ne!(at(0, h - 1), [255, 0, 0], "dòng dưới cùng là màu nền");
    }
}
