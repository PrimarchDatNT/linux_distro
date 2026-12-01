//! Tỉ lệ vẽ của một bề mặt Wayland.

/// Tỉ lệ để vẽ ảnh cho bề mặt có tỉ lệ màn hình `scale`. Có viewport thì vẽ đúng tỉ lệ lẻ (1.25,
/// 1.5…); không có thì ảnh phải đúng bằng cỡ logic × một tỉ lệ nguyên.
pub fn buffer_scale(scale: f32, has_viewport: bool) -> f32 {
    if has_viewport { scale } else { scale.round().max(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_without_viewport() {
        assert_eq!(buffer_scale(1.5, true), 1.5);
        assert_eq!(buffer_scale(1.5, false), 2.0);
        assert_eq!(buffer_scale(0.5, false), 1.0);
    }
}
