//! Khi nào vẽ khung kế tiếp của một màn hình: màn hình còn thay đổi chưa vẽ lúc vừa hiện khung (vblank),
//! thì đợi một lúc rồi mới vẽ, để app kịp gửi khung mới (độ trễ thấp hơn), nhưng vẫn phải chừa đủ thời
//! gian dựng cảnh và để GPU vẽ xong trước vblank kế tiếp.
//!
//! Trước đây đợi cố định 60% chu kỳ (như anvil): ở 60 Hz còn 6,7 ms, ở 100 Hz chỉ còn 4 ms và khung
//! nào dựng cảnh quá ~2 ms (app vẽ bằng CPU như Konsole, compositor phải chép ảnh lên GPU) là lỡ nhịp.
//! Giờ chừa ít nhất `MIN_BUDGET`, và nhiều hơn nếu gần đây có lần dựng cảnh lâu (đỉnh giảm dần,
//! nửa đi sau mỗi `HALF_LIFE`): 60 Hz vẫn đợi 10 ms như cũ, 100 Hz đợi 4 ms, 144 Hz gần như vẽ ngay.
//!
//! Thời gian dựng cảnh gồm cả chép ảnh của app vẽ bằng CPU lên GPU (đầu lần vẽ). Phần GPU vẽ sau khi CPU
//! xong đo bằng fence của khung (`record_gpu`), cũng giữ đỉnh giảm dần: chừa đỉnh đó cộng `FLIP_MARGIN`.
//! Chưa đo được (GPU không xuất được fence, hay khung chưa phải vẽ lần nào) thì chừa `GPU_MARGIN` như cũ.
//! Màn 4K, app gửi cả cửa sổ: chép ảnh 4–6 ms, GPU 1–2 ms, nên một khoản cố định là không đủ.

use std::time::{Duration, Instant};

/// Thời gian chừa tối thiểu từ lúc bắt đầu vẽ tới vblank.
pub const MIN_BUDGET: Duration = Duration::from_millis(6);
/// Sau khi CPU dựng cảnh xong: GPU vẽ và đưa khung lên (đo ở 100 Hz: CPU xong muộn hơn ~8 ms sau
/// vblank, tức còn dưới ~2 ms, là lỡ). Dùng khi chưa đo được GPU.
pub const GPU_MARGIN: Duration = Duration::from_millis(3);
/// Từ lúc GPU vẽ xong tới hạn chót để kernel kịp lật khung ở vblank kế tiếp, cộng độ trễ của vòng sự
/// kiện khi báo fence đã xong (số đo GPU hơi dài hơn thật).
pub const FLIP_MARGIN: Duration = Duration::from_millis(1);
/// Không đợi quá phần này của chu kỳ (giữ như cũ ở 60 Hz).
const MAX_DELAY: f64 = 0.6;
/// Đỉnh thời gian dựng cảnh giảm một nửa sau mỗi chừng này.
const HALF_LIFE: Duration = Duration::from_secs(1);

/// Thời gian dựng cảnh gần đây của một màn hình.
#[derive(Debug, Default, Clone)]
pub struct Pacing {
    /// Lần dựng cảnh (CPU, gồm chép ảnh) lâu nhất gần đây.
    cpu: Peak,
    /// GPU vẽ xong lâu nhất sau khi CPU xong, gần đây; chưa ghi lần nào thì chưa đo được.
    gpu: Peak,
}

/// Giá trị lớn nhất gần đây, giảm một nửa sau mỗi [`HALF_LIFE`].
#[derive(Debug, Default, Clone)]
struct Peak {
    value: Duration,
    at: Option<Instant>,
}

impl Peak {
    fn at(&self, now: Instant) -> Duration {
        let Some(at) = self.at else { return Duration::ZERO };
        let halves = now.saturating_duration_since(at).as_secs_f64() / HALF_LIFE.as_secs_f64();
        self.value.mul_f64(0.5f64.powf(halves))
    }

    fn record(&mut self, v: Duration, now: Instant) {
        self.value = self.at(now).max(v);
        self.at = Some(now);
    }
}

impl Pacing {
    /// Ghi một lần dựng cảnh mất `busy` (CPU, gồm chép ảnh), xong lúc `now`.
    pub fn record(&mut self, busy: Duration, now: Instant) {
        self.cpu.record(busy, now);
    }

    /// Ghi một khung GPU vẽ xong `tail` sau khi CPU dựng cảnh xong (biết lúc `now`).
    pub fn record_gpu(&mut self, tail: Duration, now: Instant) {
        self.gpu.record(tail, now);
    }

    /// Đỉnh thời gian dựng cảnh tính tới lúc `now` (đã giảm theo thời gian).
    pub fn peak_at(&self, now: Instant) -> Duration {
        self.cpu.at(now)
    }

    /// Thời gian chừa cho GPU và lật khung sau khi CPU xong.
    fn gpu_margin(&self, now: Instant) -> Duration {
        if self.gpu.at.is_some() { self.gpu.at(now) + FLIP_MARGIN } else { GPU_MARGIN }
    }

    /// Đợi bao lâu sau vblank rồi mới vẽ khung kế tiếp, ở chu kỳ làm mới `frame`.
    pub fn delay(&self, frame: Duration, now: Instant) -> Duration {
        let budget = (self.peak_at(now) + self.gpu_margin(now)).max(MIN_BUDGET);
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

    #[test]
    fn measured_gpu_time_replaces_the_fixed_margin() {
        let t0 = Instant::now();
        // GPU nhanh: chừa GPU + 1 ms thay vì 3 ms; ở 60 Hz vẫn bị chặn ở 60% chu kỳ, 100 Hz vẫn tối thiểu 6 ms.
        let mut p = Pacing::default();
        p.record(Duration::from_millis(1), t0);
        p.record_gpu(Duration::from_micros(500), t0);
        assert!((ms(p.delay(HZ60, t0)) - 10.0).abs() < 0.01);
        assert!((ms(p.delay(HZ100, t0)) - 4.0).abs() < 0.01);
        // 4K, app gửi cả cửa sổ: chép ảnh 5 ms + dựng 1 ms, GPU 2 ms: chừa 6 + 2 + 1 = 9 ms.
        let mut q = Pacing::default();
        q.record(Duration::from_millis(6), t0);
        q.record_gpu(Duration::from_millis(2), t0);
        assert!((ms(q.delay(HZ60, t0)) - 7.67).abs() < 0.01, "{}", ms(q.delay(HZ60, t0)));
        // Một khung GPU chậm (5 ms) kéo lùi lần vẽ, rồi đỉnh giảm dần như phần CPU.
        q.record_gpu(Duration::from_millis(5), t0);
        assert!((ms(q.delay(HZ60, t0)) - 4.67).abs() < 0.01);
        let t2 = t0 + Duration::from_secs(2);
        assert!(ms(q.delay(HZ60, t2)) > 8.0, "hai giây sau gần như về mức thường");
    }
}
