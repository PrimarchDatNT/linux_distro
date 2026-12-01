//! Vùng bấm được trên một ảnh (pixel logic) và tìm vùng dưới con trỏ.

/// Một vùng bấm được: hình chữ nhật [x0, x1) × [y0, y1), kèm việc khi bấm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region<H> {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub hit: H,
}

impl<H> Region<H> {
    /// Vùng bắt đầu ở (x, y), rộng `w`, cao `h`.
    pub fn rect(x: f32, y: f32, w: f32, h: f32, hit: H) -> Self {
        Self { x0: x, y0: y, x1: x + w, y1: y + h, hit }
    }

    /// Vùng theo chiều ngang, cao suốt (một hàng như thanh bar).
    pub fn span(x0: f32, x1: f32, hit: H) -> Self {
        Self { x0, y0: f32::NEG_INFINITY, x1, y1: f32::INFINITY, hit }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// Vùng dưới điểm (x, y); vùng thêm trước được ưu tiên (nút nhỏ thêm trước ô lớn chứa nó).
pub fn hit_test<H: Copy>(regions: &[Region<H>], x: f32, y: f32) -> Option<H> {
    regions.iter().find(|r| r.contains(x, y)).map(|r| r.hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_regions_win() {
        let regions = [Region::rect(10.0, 10.0, 40.0, 40.0, 'a'), Region::rect(0.0, 0.0, 160.0, 60.0, 'b'), Region::span(200.0, 220.0, 'c')];
        assert_eq!(hit_test(&regions, 20.0, 20.0), Some('a'));
        assert_eq!(hit_test(&regions, 100.0, 20.0), Some('b'));
        assert_eq!(hit_test(&regions, 210.0, -5.0), Some('c'), "vùng một hàng không xét chiều dọc");
        assert_eq!(hit_test(&regions, 50.0, 20.0), Some('b'), "mép phải không thuộc vùng");
        assert_eq!(hit_test(&regions, 180.0, 20.0), None);
    }
}
