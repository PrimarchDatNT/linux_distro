//! Cuộn chuột trên biểu tượng khay: đổi đơn vị cuộn của Wayland sang lệnh cuộn của app (quy ước
//! KDE), gom bàn di chuột thành từng nấc.

/// Lượng cuộn của một trục theo đơn vị 120 mỗi nấc (dương = xuống/phải như Wayland). Bánh xe
/// chuột báo `value120` (seat bản 8 trở lên) hoặc `discrete`; bàn di chuột chỉ báo khoảng cách,
/// khoảng 15 đơn vị một nấc.
pub fn axis_amount(value120: i32, discrete: i32, absolute: f64) -> f64 {
    if value120 != 0 {
        value120 as f64
    } else if discrete != 0 {
        discrete as f64 * 120.0
    } else {
        absolute * 8.0
    }
}

/// Gom các lần cuộn trên một biểu tượng thành từng nấc trọn vẹn, để bàn di chuột (mỗi khung hình
/// một chút) không gửi cho app hàng chục lệnh mỗi giây.
#[derive(Default)]
pub struct ScrollAcc {
    key: Option<String>,
    acc: [f64; 2],
}

impl ScrollAcc {
    /// Cộng thêm `amount` = [dọc, ngang] (đơn vị của `axis_amount`) trên biểu tượng `key`; trả về
    /// các lệnh cuộn cần gửi, dạng (delta theo quy ước của `TrayAction::Scroll`, ngang?).
    pub fn add(&mut self, key: &str, amount: [f64; 2]) -> Vec<(i32, bool)> {
        if self.key.as_deref() != Some(key) {
            self.key = Some(key.to_string());
            self.acc = [0.0; 2];
        }
        let mut out = Vec::new();
        for (axis, horizontal) in [(0, false), (1, true)] {
            self.acc[axis] += amount[axis];
            let steps = (self.acc[axis] / 120.0).trunc();
            if steps != 0.0 {
                self.acc[axis] -= steps * 120.0;
                // Wayland: dương là xuống/phải; KDE: dương là lên/trái.
                out.push((-(steps as i32) * 120, horizontal));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_sends_whole_notches_with_kde_sign() {
        // Một nấc bánh xe xuống, seat mới (value120) hay cũ (discrete): một lệnh −120.
        assert_eq!(axis_amount(120, 0, 15.0), 120.0);
        assert_eq!(axis_amount(0, 1, 10.0), 120.0);
        let mut s = ScrollAcc::default();
        assert_eq!(s.add("a", [120.0, 0.0]), vec![(-120, false)]);
        assert_eq!(s.add("a", [-240.0, 0.0]), vec![(240, false)]);
        // Bàn di chuột: từng chút một, đủ một nấc mới gửi.
        let small = axis_amount(0, 0, 4.0);
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert_eq!(s.add("a", [small, 0.0]), vec![(-120, false)]);
        // Sang biểu tượng khác thì phần lẻ cũ bị bỏ; trục ngang tính riêng.
        assert!(s.add("a", [100.0, 0.0]).is_empty());
        assert!(s.add("b", [100.0, -120.0]) == vec![(120, true)]);
    }
}
