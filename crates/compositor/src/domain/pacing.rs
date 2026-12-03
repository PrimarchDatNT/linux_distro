//! Khi nào vẽ khung kế tiếp của một màn hình: màn hình còn thay đổi chưa vẽ lúc vừa hiện khung (vblank),
//! thì đợi một lúc rồi mới vẽ, để app kịp gửi khung mới (độ trễ thấp hơn), nhưng vẫn phải chừa đủ thời
//! gian dựng cảnh và để GPU vẽ xong trước vblank kế tiếp.
//!
//! Trước đây đợi cố định 60% chu kỳ (như anvil): ở 60 Hz còn 6,7 ms, ở 100 Hz chỉ còn 4 ms và khung
//! nào dựng cảnh quá ~2 ms (app vẽ bằng CPU như Konsole, compositor phải chép ảnh lên GPU) là lỡ nhịp.
//! Giờ chừa ít nhất `MIN_BUDGET`, và nhiều hơn nếu gần đây có lần dựng cảnh lâu (đỉnh giảm dần,
//! nửa đi sau mỗi `HALF_LIFE`): 60 Hz vẫn đợi 10 ms như cũ, 100 Hz đợi 4 ms, 144 Hz gần như vẽ ngay.

use std::time::{Duration, Instant};

/// Thời gian chừa tối thiểu từ lúc bắt đầu vẽ tới vblank.
pub const MIN_BUDGET: Duration = Duration::from_millis(6);
/// Sau khi CPU dựng cảnh xong: GPU vẽ và đưa khung lên (đo ở 100 Hz: CPU xong muộn hơn ~8 ms sau
/// vblank, tức còn dưới ~2 ms, là lỡ).
pub const GPU_MARGIN: Duration = Duration::from_millis(3);
/// Không đợi quá phần này của chu kỳ (giữ như cũ ở 60 Hz).
const MAX_DELAY: f64 = 0.6;
/// Đỉnh thời gian dựng cảnh giảm một nửa sau mỗi chừng này.
const HALF_LIFE: Duration = Duration::from_secs(1);

/// Thời gian dựng cảnh gần đây của một màn hình.
#[derive(Debug, Default, Clone)]
pub struct Pacing {
    /// Lần dựng cảnh lâu nhất gần đây, tính tới lúc `at`.
    peak: Duration,
    at: Option<Instant>,
}

impl Pacing {
    /// Ghi một lần dựng cảnh mất `busy`, xong lúc `now`.
    pub fn record(&mut self, busy: Duration, now: Instant) {
        self.peak = self.peak_at(now).max(busy);
        self.at = Some(now);
    }

    /// Đỉnh thời gian dựng cảnh tính tới lúc `now` (đã giảm theo thời gian).
    pub fn peak_at(&self, now: Instant) -> Duration {
        let Some(at) = self.at else { return Duration::ZERO };
        let halves = now.saturating_duration_since(at).as_secs_f64() / HALF_LIFE.as_secs_f64();
        self.peak.mul_f64(0.5f64.powf(halves))
    }

    /// Đợi bao lâu sau vblank rồi mới vẽ khung kế tiếp, ở chu kỳ làm mới `frame`.
    pub fn delay(&self, frame: Duration, now: Instant) -> Duration {
        let budget = (self.peak_at(now) + GPU_MARGIN).max(MIN_BUDGET);
        frame.saturating_sub(budget).min(frame.mul_f64(MAX_DELAY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ60: Duration = Duration::from_nanos(16_666_667);
    const HZ100: Duration = Duration::from_millis(10);
    const HZ144: Duration = Duration::from_nanos(6_944_444);

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    #[test]
    fn quiet_screens_wait_less_at_high_refresh() {
        let p = Pacing::default();
        let now = Instant::now();
        assert!((ms(p.delay(HZ60, now)) - 10.0).abs() < 0.01, "60 Hz giữ như cũ (60%)");
        assert!((ms(p.delay(HZ100, now)) - 4.0).abs() < 0.01, "100 Hz chừa 6 ms");
        assert!(ms(p.delay(HZ144, now)) < 1.0, "144 Hz gần như vẽ ngay");
        assert_eq!(p.delay(Duration::from_millis(4), now), Duration::ZERO, "240 Hz: vẽ ngay");
    }

    #[test]
    fn a_slow_frame_makes_the_next_ones_start_earlier_for_a_while() {
        let mut p = Pacing::default();
        let t0 = Instant::now();
        p.record(Duration::from_micros(300), t0);
        assert!((ms(p.delay(HZ100, t0)) - 4.0).abs() < 0.01, "dựng nhanh: chừa tối thiểu");
        p.record(Duration::from_millis(6), t0);
        assert!((ms(p.delay(HZ100, t0)) - 1.0).abs() < 0.01, "vừa dựng 6 ms: chừa 6 + 3 ms");
        // Đỉnh giảm một nửa sau 1 giây (3 ms + 3 ms = 6 ms chừa), lần dựng nhanh không xoá ngay đỉnh.
        let t1 = t0 + Duration::from_secs(1);
        p.record(Duration::from_micros(300), t1);
        assert!((ms(p.peak_at(t1)) - 3.0).abs() < 0.01);
        assert!((ms(p.delay(HZ100, t1)) - 4.0).abs() < 0.01);
        let t2 = t1 + Duration::from_secs(3);
        assert!(ms(p.peak_at(t2)) < 0.5, "vài giây sau thì đỉnh gần như hết");
        // 60 Hz: dựng 6 ms vẫn còn đủ chỗ, không đợi ít hơn mức cũ là bao.
        let mut q = Pacing::default();
        q.record(Duration::from_millis(6), t0);
        assert!((ms(q.delay(HZ60, t0)) - 7.67).abs() < 0.01);
    }
}
