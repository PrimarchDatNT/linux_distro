//! Số liệu hiệu năng của compositor: luôn ghi, gần như không tốn gì; chỉ tính khi có người hỏi.
//!
//! Mỗi lần vẽ một màn hình chỉ ghi vài mốc thời gian (gồm phần chép ảnh của app lên GPU, lượng đã chép,
//! và lúc GPU vẽ xong khung theo fence của nó) (`Instant::now()` đọc qua vDSO, không có
//! lời gọi hệ thống) vào một bộ đệm vòng cấp sẵn ~20 giây (`CAPACITY` khung): không cấp phát,
//! không ghi file. Mỗi lần app commit tăng một bộ đếm và ghi mốc thời gian vào một bộ đệm vòng
//! khác. Khi hỏi (`tre --stats`, lệnh IPC `stats`) compositor mới tính phân vị, số nhịp lỡ, app nào
//! vẽ nhiều, rồi trả qua socket IPC. `tre-perf` hỏi lệnh `trace`: các khung và lần commit mới, nguyên
//! dạng, mỗi lần một ít (không làm nghẽn vòng lặp chính khi trả lời).
//!
//! "Lỡ nhịp": khi compositor đang vẽ liên tục (bắt đầu vẽ trong vòng một chu kỳ sau lần hiện
//! trước, và còn ít nhất `LATE_START` tới vblank kế tiếp), hai khung liên tiếp cách nhau quá 1,5 chu
//! kỳ làm mới. Lúc máy rảnh, khung cách xa là bình thường (chỉ vẽ khi có thay đổi), không tính; thay
//! đổi tới sát vblank (app gửi khung muộn) thì không khung nào kịp, cũng không tính. Giật nặng (lỡ từ 2 nhịp) ghi một dòng vào
//! session.log, tối đa một dòng mỗi 5 giây.
//!
//! Phần đầu (ghi, tính) không phụ thuộc Smithay, có test. Phần cuối là lệnh `--stats`.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Số khung nhớ được: ~20 giây ở 100 Hz.
const CAPACITY: usize = 2048;
/// Số lần app commit nhớ được (~30 giây khi vài app cùng vẽ liên tục).
const COMMIT_CAPACITY: usize = 8192;
/// Số khung / lần commit tối đa trong một lần trả lời lệnh `trace`.
const TRACE_FRAMES: usize = 256;
const TRACE_COMMITS: usize = 512;
/// Khung đưa lên mà quá chừng này chưa hiện thì coi như xong (không chờ nữa).
const PRESENT_WAIT: Duration = Duration::from_secs(1);
/// Số lần giật nhớ được.
const HITCHES: usize = 20;
/// Ghi giật nặng vào log tối đa một lần mỗi chừng này.
const HITCH_LOG_EVERY: Duration = Duration::from_secs(5);
/// Bắt đầu vẽ khi chỉ còn ít hơn chừng này tới vblank kế tiếp thì không khung nào kịp (GPU vẽ và
/// đưa khung lên cần ~1,5–2 ms): thay đổi tới quá muộn, không tính là compositor lỡ nhịp.
const LATE_START: Duration = Duration::from_millis(2);

#[derive(Clone, Copy, Debug)]
struct Frame {
    seq: u64,
    output: u8,
    at: Instant,
    render: Duration,
    import: Duration,
    /// KiB đã chép lên GPU.
    uploaded: u32,
    gpu: Option<Duration>,
    refresh: Duration,
    queued: bool,
    direct: bool,
    cursor_plane: bool,
    elements: u32,
    latency: Option<Duration>,
    interval: Option<Duration>,
}

#[derive(Clone, Copy, Debug)]
struct CommitRec {
    seq: u64,
    at: Instant,
    window: u64,
}

#[derive(Clone, Copy, Debug)]
struct HitchRec {
    at: Instant,
    output: u8,
    interval: Duration,
    render: Duration,
    import: Duration,
    gpu: Option<Duration>,
    missed: u32,
}

/// Khung đã đưa lên, chờ màn hình hiện (vblank).
#[derive(Clone, Copy, Debug)]
pub struct Pending {
    slot: usize,
    seq: u64,
    queued_at: Instant,
    continuous: bool,
}

/// Một lần vẽ, để ghi.
#[derive(Clone, Copy, Debug)]
pub struct Rendered {
    /// Lúc bắt đầu và lúc xong (đã đưa khung lên, hoặc biết là không có gì đổi).
    pub started: Instant,
    pub done: Instant,
    /// Phần đầu lần vẽ chép ảnh của app vẽ bằng CPU lên GPU, và số byte đã chép.
    pub import: Duration,
    pub uploaded: u64,
    /// Chu kỳ làm mới của màn hình.
    pub refresh: Duration,
    /// Khung có thay đổi, đã đưa lên.
    pub queued: bool,
    /// Hiện thẳng bộ đệm của app (direct scanout).
    pub direct: bool,
    /// Con trỏ nằm trên mặt phẳng con trỏ phần cứng.
    pub cursor_plane: bool,
    pub elements: usize,
}

pub struct FrameStats {
    started: Instant,
    frames: Vec<Frame>,
    next: usize,
    seq: u64,
    outputs: Vec<String>,
    hitches: VecDeque<HitchRec>,
    commits: HashMap<u64, u64>,
    commit_log: Vec<CommitRec>,
    commit_next: usize,
    commit_seq: u64,
    last_log: Option<Instant>,
}

impl Default for FrameStats {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl FrameStats {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            frames: Vec::with_capacity(CAPACITY),
            next: 0,
            seq: 0,
            outputs: Vec::new(),
            hitches: VecDeque::with_capacity(HITCHES),
            commits: HashMap::new(),
            commit_log: Vec::with_capacity(COMMIT_CAPACITY),
            commit_next: 0,
            commit_seq: 0,
            last_log: None,
        }
    }

    fn output_index(&mut self, name: &str) -> u8 {
        match self.outputs.iter().position(|o| o == name) {
            Some(i) => i as u8,
            None => {
                self.outputs.push(name.to_string());
                (self.outputs.len() - 1) as u8
            }
        }
    }

    /// Ghi một lần vẽ màn hình `output`. `prev_vblank`: lần màn hình này hiện khung gần nhất.
    /// Trả về `Pending` nếu khung được đưa lên (gọi `presented` khi màn hình hiện nó).
    pub fn rendered(&mut self, output: &str, r: Rendered, prev_vblank: Option<Instant>) -> Option<Pending> {
        let output = self.output_index(output);
        self.seq += 1;
        let frame = Frame {
            seq: self.seq,
            output,
            at: r.started,
            render: r.done.saturating_duration_since(r.started),
            import: r.import,
            uploaded: (r.uploaded / 1024).min(u32::MAX as u64) as u32,
            gpu: None,
            refresh: r.refresh,
            queued: r.queued,
            direct: r.direct,
            cursor_plane: r.cursor_plane,
            elements: r.elements as u32,
            latency: None,
            interval: None,
        };
        let slot = if self.frames.len() < CAPACITY {
            self.frames.push(frame);
            self.frames.len() - 1
        } else {
            let slot = self.next;
            self.frames[slot] = frame;
            slot
        };
        self.next = (slot + 1) % CAPACITY;
        let continuous = prev_vblank.is_some_and(|v| r.started.saturating_duration_since(v) + LATE_START < r.refresh);
        r.queued.then_some(Pending { slot, seq: self.seq, queued_at: r.done, continuous })
    }

    /// Màn hình đã hiện khung `p` lúc `now`; `prev_vblank`: lần hiện trước đó của màn hình này.
    pub fn presented(&mut self, p: Pending, now: Instant, prev_vblank: Option<Instant>) {
        let Some(frame) = self.frames.get_mut(p.slot).filter(|f| f.seq == p.seq) else { return };
        frame.latency = Some(now.saturating_duration_since(p.queued_at));
        let Some(interval) = prev_vblank.filter(|_| p.continuous).map(|v| now.saturating_duration_since(v)) else { return };
        frame.interval = Some(interval);
        let missed = missed_vblanks(interval, frame.refresh);
        if missed == 0 {
            return;
        }
        let rec = HitchRec { at: frame.at, output: frame.output, interval, render: frame.render, import: frame.import, gpu: frame.gpu, missed };
        if self.hitches.len() == HITCHES {
            self.hitches.pop_front();
        }
        self.hitches.push_back(rec);
        if missed >= 2 && self.last_log.is_none_or(|t| now.saturating_duration_since(t) >= HITCH_LOG_EVERY) {
            self.last_log = Some(now);
            eprintln!(
                "Giật hình {}: hai khung cách {:.1} ms (lỡ {missed} nhịp ở {:.0} Hz), dựng cảnh {:.2} ms (chép ảnh {:.2} ms), GPU {} (tre --stats để xem thêm)",
                self.outputs[rec.output as usize],
                ms(interval),
                1.0 / frame.refresh.as_secs_f64(),
                ms(rec.render),
                ms(rec.import),
                rec.gpu.map_or("không đo được".to_string(), |g| format!("{:.2} ms", ms(g))),
            );
        }
    }

    /// GPU đã vẽ xong khung `p` lúc `gpu` sau khi CPU dựng cảnh xong (theo fence của khung).
    pub fn gpu_done(&mut self, p: Pending, gpu: Duration) {
        if let Some(frame) = self.frames.get_mut(p.slot).filter(|f| f.seq == p.seq) {
            frame.gpu = Some(gpu);
        }
    }

    /// App (cửa sổ `id`) vừa commit.
    pub fn commit(&mut self, id: u64) {
        self.commit_at(id, Instant::now());
    }

    fn commit_at(&mut self, id: u64, at: Instant) {
        *self.commits.entry(id).or_insert(0) += 1;
        self.commit_seq += 1;
        let rec = CommitRec { seq: self.commit_seq, at, window: id };
        if self.commit_log.len() < COMMIT_CAPACITY {
            self.commit_log.push(rec);
        } else {
            self.commit_log[self.commit_next] = rec;
        }
        self.commit_next = (self.commit_next + 1) % COMMIT_CAPACITY;
    }

    /// Khung và lần commit có số thứ tự lớn hơn `since_frame` / `since_commit` (lệnh `trace`), cũ
    /// trước, mỗi lần tối đa [`TRACE_FRAMES`] / [`TRACE_COMMITS`]. Khung dừng ở khung đầu tiên chưa
    /// xong (đưa lên, chưa hiện, chưa quá [`PRESENT_WAIT`]): mọi khung đã gửi không đổi nữa, người
    /// hỏi lần sau chỉ cần đưa số thứ tự lớn nhất đã nhận.
    pub fn trace(&self, now: Instant, since_frame: u64, since_commit: u64, app: impl Fn(u64) -> Option<(String, Option<u32>)>) -> ipc::Trace {
        let secs = |at: Instant| at.saturating_duration_since(self.started).as_secs_f64();
        let mut fresh: Vec<&Frame> = self.frames.iter().filter(|f| f.seq > since_frame).collect();
        fresh.sort_by_key(|f| f.seq);
        let done = |f: &Frame| !f.queued || f.latency.is_some() || now.saturating_duration_since(f.at) > PRESENT_WAIT;
        let settled = fresh.iter().take_while(|f| done(f)).count();
        let frames: Vec<ipc::TraceFrame> = fresh[..settled]
            .iter()
            .take(TRACE_FRAMES)
            .map(|f| ipc::TraceFrame {
                seq: f.seq,
                output: f.output,
                t: secs(f.at),
                refresh_ms: ms(f.refresh),
                render_ms: ms(f.render),
                import_ms: ms(f.import),
                upload_kb: f.uploaded,
                gpu_ms: f.gpu.map(ms),
                queued: f.queued,
                direct: f.direct,
                cursor_plane: f.cursor_plane,
                elements: f.elements,
                latency_ms: f.latency.map(ms),
                interval_ms: f.interval.map(ms),
                missed: f.interval.map_or(0, |iv| missed_vblanks(iv, f.refresh)),
            })
            .collect();
        let mut new_commits: Vec<&CommitRec> = self.commit_log.iter().filter(|c| c.seq > since_commit).collect();
        new_commits.sort_by_key(|c| c.seq);
        let more = settled > TRACE_FRAMES || new_commits.len() > TRACE_COMMITS;
        let commits: Vec<ipc::TraceCommit> =
            new_commits.iter().take(TRACE_COMMITS).map(|c| ipc::TraceCommit { seq: c.seq, t: secs(c.at), window: c.window }).collect();
        let mut ids: Vec<u64> = commits.iter().map(|c| c.window).collect();
        ids.sort_unstable();
        ids.dedup();
        let windows = ids.into_iter().filter_map(|id| app(id).map(|(app_id, pid)| ipc::TraceWindow { id, app_id, pid })).collect();
        ipc::Trace { now: secs(now), outputs: self.outputs.clone(), frames, commits, windows, more }
    }

    /// Cửa sổ đã đóng.
    pub fn forget(&mut self, id: u64) {
        self.commits.remove(&id);
    }

    /// Số liệu `seconds` giây gần nhất (tính lùi từ `now`), kèm `frames` khung chi tiết gần nhất.
    /// `app`: tên app và tiến trình của cửa sổ.
    pub fn report(&self, now: Instant, seconds: u32, frames: u32, app: impl Fn(u64) -> Option<(String, Option<u32>)>) -> ipc::Stats {
        let uptime = now.saturating_duration_since(self.started);
        let window = Duration::from_secs(seconds.max(1) as u64).min(uptime.max(Duration::from_millis(1)));
        let from = now.checked_sub(window).unwrap_or(self.started);
        let recent: Vec<&Frame> = self.frames.iter().filter(|f| f.at >= from).collect();
        let outputs = self
            .outputs
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mine: Vec<&&Frame> = recent.iter().filter(|f| f.output as usize == i).collect();
                let refresh = mine.iter().map(|f| f.refresh).max().unwrap_or_default();
                let queued: Vec<&&&Frame> = mine.iter().filter(|f| f.queued).collect();
                ipc::OutputStats {
                    name: name.clone(),
                    refresh_hz: if refresh.is_zero() { 0.0 } else { (1.0 / refresh.as_secs_f64()) as f32 },
                    presented: queued.len() as u32,
                    empty: (mine.len() - queued.len()) as u32,
                    direct: queued.iter().filter(|f| f.direct).count() as u32,
                    cursor_plane: queued.iter().filter(|f| f.cursor_plane).count() as u32,
                    missed: mine.iter().filter_map(|f| f.interval.map(|iv| missed_vblanks(iv, f.refresh))).sum(),
                    render_ms: percentiles(mine.iter().map(|f| ms(f.render)).collect()),
                    // Chỉ các lần vẽ có chép ảnh: số 0 của các lần không chép làm phân vị không nói gì.
                    import_ms: percentiles(mine.iter().filter(|f| f.uploaded > 0).map(|f| ms(f.import)).collect()),
                    upload_mb_s: (mine.iter().map(|f| f.uploaded as f64).sum::<f64>() / 1024.0 / window.as_secs_f64()) as f32,
                    gpu_ms: percentiles(mine.iter().filter_map(|f| f.gpu.map(ms)).collect()),
                    latency_ms: percentiles(mine.iter().filter_map(|f| f.latency.map(ms)).collect()),
                    interval_ms: percentiles(mine.iter().filter_map(|f| f.interval.map(ms)).collect()),
                }
            })
            .collect();
        let mut commits: Vec<ipc::AppCommits> = self
            .commits
            .iter()
            .filter_map(|(&id, &n)| app(id).map(|(app_id, pid)| ipc::AppCommits { id, app_id, pid, commits: n }))
            .collect();
        commits.sort_by_key(|c| std::cmp::Reverse(c.commits));
        let hitches = self
            .hitches
            .iter()
            .rev()
            .map(|h| ipc::Hitch {
                ago: now.saturating_duration_since(h.at).as_secs_f32(),
                output: self.outputs[h.output as usize].clone(),
                interval_ms: ms(h.interval),
                render_ms: ms(h.render),
                import_ms: ms(h.import),
                gpu_ms: h.gpu.map(ms),
                missed: h.missed,
            })
            .collect();
        let mut latest: Vec<&Frame> = self.frames.iter().collect();
        latest.sort_by_key(|f| std::cmp::Reverse(f.seq));
        let frames = latest
            .into_iter()
            .take(frames as usize)
            .map(|f| ipc::FrameRow {
                ago_ms: ms(now.saturating_duration_since(f.at)),
                output: self.outputs[f.output as usize].clone(),
                render_ms: ms(f.render),
                import_ms: ms(f.import),
                upload_kb: f.uploaded,
                gpu_ms: f.gpu.map(ms),
                queued: f.queued,
                direct: f.direct,
                cursor_plane: f.cursor_plane,
                elements: f.elements,
                latency_ms: f.latency.map(ms),
                interval_ms: f.interval.map(ms),
            })
            .collect();
        ipc::Stats { seconds: window.as_secs_f32(), uptime: uptime.as_secs_f64(), outputs, commits, hitches, frames }
    }
}

/// Số nhịp bị lỡ khi hai khung liên tiếp cách nhau `interval` ở chu kỳ `refresh`.
fn missed_vblanks(interval: Duration, refresh: Duration) -> u32 {
    if refresh.is_zero() || interval.as_secs_f64() < refresh.as_secs_f64() * 1.5 {
        return 0;
    }
    (interval.as_secs_f64() / refresh.as_secs_f64()).round() as u32 - 1
}

fn ms(d: Duration) -> f32 {
    (d.as_secs_f64() * 1000.0) as f32
}

fn percentiles(mut v: Vec<f32>) -> ipc::Percentiles {
    if v.is_empty() {
        return ipc::Percentiles::default();
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    ipc::Percentiles { p50: at(0.50), p95: at(0.95), p99: at(0.99), max: v[v.len() - 1] }
}

// ----- lệnh `tre --stats` -----

#[cfg(test)]
mod tests {
    use super::*;

    const HZ100: Duration = Duration::from_millis(10);

    fn frame(st: &mut FrameStats, t0: Instant, start_ms: u64, render_ms: u64, queued: bool, prev: Option<Instant>) -> Option<Pending> {
        let started = t0 + Duration::from_millis(start_ms);
        let r = Rendered {
            started,
            done: started + Duration::from_millis(render_ms),
            import: Duration::ZERO,
            uploaded: 0,
            refresh: HZ100,
            queued,
            direct: false,
            cursor_plane: true,
            elements: 5,
        };
        st.rendered("HDMI-A-1", r, prev)
    }

    #[test]
    fn steady_frames_have_no_misses_and_a_late_one_is_a_hitch() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let mut vblank = t0;
        // 50 khung đều 10 ms: vẽ 6 ms sau vblank, hiện ở vblank sau.
        for i in 0..50u64 {
            let p = frame(&mut st, t0, i * 10 + 6, 1, true, Some(vblank)).unwrap();
            let now = t0 + Duration::from_millis((i + 1) * 10);
            st.presented(p, now, Some(vblank));
            vblank = now;
        }
        // Một khung vẽ lâu, hiện trễ hai nhịp.
        let p = frame(&mut st, t0, 506, 22, true, Some(vblank)).unwrap();
        let now = vblank + Duration::from_millis(30);
        st.presented(p, now, Some(vblank));
        let r = st.report(now, 10, 3, |_| None);
        let o = &r.outputs[0];
        assert_eq!(o.presented, 51);
        assert_eq!(o.missed, 2);
        assert!((o.interval_ms.p50 - 10.0).abs() < 0.01, "{:?}", o.interval_ms);
        assert!((o.interval_ms.max - 30.0).abs() < 0.01);
        assert_eq!(o.cursor_plane, 51);
        assert_eq!(r.hitches.len(), 1);
        assert_eq!(r.hitches[0].missed, 2);
        assert_eq!(r.frames.len(), 3);
        assert!((r.frames[0].render_ms - 22.0).abs() < 0.01, "mới nhất trước");
    }

    #[test]
    fn idle_wakeups_and_empty_renders_are_not_misses() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let p = frame(&mut st, t0, 0, 1, true, None).unwrap();
        st.presented(p, t0 + Duration::from_millis(10), None);
        // Rảnh 2 giây rồi mới vẽ: không phải lỡ nhịp.
        let prev = Some(t0 + Duration::from_millis(10));
        let p = frame(&mut st, t0, 2000, 1, true, prev).unwrap();
        st.presented(p, t0 + Duration::from_millis(2010), prev);
        assert!(frame(&mut st, t0, 2020, 1, false, None).is_none(), "không đổi gì: không chờ vblank");
        let r = st.report(t0 + Duration::from_millis(2100), 10, 0, |_| None);
        assert_eq!(r.outputs[0].missed, 0);
        assert_eq!(r.outputs[0].empty, 1);
        assert!(r.hitches.is_empty());
    }

    #[test]
    fn changes_arriving_right_before_vblank_are_not_misses() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let vblank = Some(t0);
        // Thay đổi tới 9 ms sau vblank (ở 100 Hz, còn 1 ms): không thể kịp, hiện ở vblank sau nữa.
        let p = frame(&mut st, t0, 9, 0, true, vblank).unwrap();
        let late = t0 + Duration::from_millis(20);
        st.presented(p, late, vblank);
        // Còn 3 ms mà vẫn trễ: compositor lỡ nhịp.
        let p = frame(&mut st, t0, 27, 1, true, Some(late)).unwrap();
        st.presented(p, t0 + Duration::from_millis(40), Some(late));
        let r = st.report(t0 + Duration::from_millis(50), 10, 0, |_| None);
        assert_eq!(r.outputs[0].missed, 1, "chỉ khung thứ hai");
        assert_eq!(r.hitches.len(), 1);
    }

    #[test]
    fn ring_keeps_the_latest_frames_and_window_filters() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        for i in 0..(CAPACITY as u64 + 100) {
            frame(&mut st, t0, i * 10, 1, false, None);
        }
        assert_eq!(st.frames.len(), CAPACITY);
        let now = t0 + Duration::from_millis((CAPACITY as u64 + 100) * 10);
        let r = st.report(now, 5, 1, |_| None);
        assert_eq!(r.outputs[0].empty, 500, "5 giây ở 100 lần/giây");
        assert!(r.frames[0].ago_ms <= 10.0);
    }

    #[test]
    fn commits_are_counted_per_open_window() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        for _ in 0..30 {
            st.commit(7);
        }
        st.commit(8);
        st.forget(8);
        let r = st.report(t0 + Duration::from_secs(1), 10, 0, |id| Some((format!("app{id}"), Some(100))));
        assert_eq!(r.commits.len(), 1);
        assert_eq!((r.commits[0].app_id.as_str(), r.commits[0].commits), ("app7", 30));
    }

    #[test]
    fn trace_sends_settled_frames_and_commits_in_chunks() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let mut vblank = None;
        for i in 0..300u64 {
            let p = frame(&mut st, t0, i * 10 + 6, 1, true, vblank).unwrap();
            let now = t0 + Duration::from_millis((i + 1) * 10);
            st.presented(p, now, vblank);
            vblank = Some(now);
            st.commit_at(7, t0 + Duration::from_millis(i * 10 + 2));
        }
        // Khung cuối đã đưa lên, chưa hiện: chưa gửi.
        let pending = frame(&mut st, t0, 3006, 1, true, vblank).unwrap();
        let now = t0 + Duration::from_millis(3008);
        let name = |id: u64| (id == 7).then(|| ("slack".to_string(), Some(42)));
        let a = st.trace(now, 0, 0, name);
        assert_eq!(a.outputs, ["HDMI-A-1"]);
        assert_eq!(a.frames.len(), TRACE_FRAMES);
        assert!(a.more, "còn khung chưa gửi");
        assert_eq!(a.frames[0].seq, 1);
        assert!((a.frames[1].t - 0.016).abs() < 1e-6 && a.frames[1].latency_ms.is_some());
        assert_eq!(a.commits.len(), 300);
        assert_eq!(a.windows, [ipc::TraceWindow { id: 7, app_id: "slack".into(), pid: Some(42) }]);
        let b = st.trace(now, a.frames.last().unwrap().seq, a.commits.last().unwrap().seq, name);
        assert_eq!(b.frames.len(), 300 - TRACE_FRAMES, "dừng trước khung chưa hiện");
        assert!(b.commits.is_empty() && b.windows.is_empty() && !b.more);
        assert!((b.now - 3.008).abs() < 1e-6);
        // Hiện trễ một nhịp: gửi kèm số nhịp lỡ.
        st.presented(pending, t0 + Duration::from_millis(3020), vblank);
        let c = st.trace(now, b.frames.last().unwrap().seq, 300, name);
        assert_eq!((c.frames.len(), c.frames[0].missed), (1, 1));
        // Vòng commit đầy thì chỉ còn các lần mới nhất.
        for i in 0..COMMIT_CAPACITY as u64 + 10 {
            st.commit_at(8, t0 + Duration::from_micros(i));
        }
        let d = st.trace(now, u64::MAX, 0, |_| None);
        assert_eq!(d.commits[0].seq, 300 + 11);
        assert!(d.more && d.frames.is_empty());
    }

    /// Chi phí ghi mỗi khung (đo bằng `cargo test --release -p compositor -- --ignored overhead --nocapture`).
    #[test]
    #[ignore]
    fn overhead_per_frame() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let n = 1_000_000u64;
        let mut vblank = Some(t0);
        let start = Instant::now();
        for i in 0..n {
            let at = Instant::now();
            let r = Rendered {
                started: at,
                done: Instant::now(),
                import: Duration::ZERO,
                uploaded: 0,
                refresh: HZ100,
                queued: true,
                direct: false,
                cursor_plane: true,
                elements: 8,
            };
            if let Some(p) = st.rendered("HDMI-A-1", r, vblank) {
                let now = Instant::now();
                st.presented(p, now, vblank);
                vblank = Some(now);
            }
            st.commit(i % 4);
        }
        let per = start.elapsed().as_nanos() as f64 / n as f64;
        println!("ghi một khung (kèm 3 lần đọc đồng hồ và một commit): {per:.0} ns");
        assert!(per < 2000.0, "{per} ns");
    }

    #[test]
    fn uploads_and_gpu_time_are_reported_per_frame() {
        let t0 = Instant::now();
        let mut st = FrameStats::new(t0);
        let mut vblank = None;
        // 100 khung: một nửa có chép 8 MB mất 4 ms (trong 5 ms dựng cảnh), GPU xong sau 1 ms.
        for i in 0..100u64 {
            let started = t0 + Duration::from_millis(i * 10 + 3);
            let big = i % 2 == 0;
            let r = Rendered {
                started,
                done: started + Duration::from_millis(if big { 5 } else { 1 }),
                import: Duration::from_millis(if big { 4 } else { 0 }),
                uploaded: if big { 8 << 20 } else { 0 },
                refresh: HZ100,
                queued: true,
                direct: false,
                cursor_plane: true,
                elements: 3,
            };
            let p = st.rendered("DP-1", r, vblank).unwrap();
            st.gpu_done(p, Duration::from_millis(1));
            let now = t0 + Duration::from_millis((i + 1) * 10);
            st.presented(p, now, vblank);
            vblank = Some(now);
        }
        let now = t0 + Duration::from_millis(1000);
        let r = st.report(now, 1, 1, |_| None);
        let o = &r.outputs[0];
        assert!((o.import_ms.p50 - 4.0).abs() < 0.01, "chỉ tính các lần có chép: {:?}", o.import_ms);
        assert!((o.upload_mb_s - 400.0).abs() < 1.0, "50 lần × 8 MB trong 1 giây: {}", o.upload_mb_s);
        assert!((o.gpu_ms.p50 - 1.0).abs() < 0.01);
        assert_eq!(r.frames[0].gpu_ms, Some(1.0));
        let t = st.trace(now, 0, 0, |_| None);
        assert_eq!((t.frames[0].upload_kb, t.frames[0].import_ms, t.frames[1].upload_kb), (8192, 4.0, 0));
        assert_eq!(t.frames[0].gpu_ms, Some(1.0));
    }

    #[test]
    fn missed_vblank_math() {
        assert_eq!(missed_vblanks(Duration::from_millis(10), HZ100), 0);
        assert_eq!(missed_vblanks(Duration::from_millis(14), HZ100), 0);
        assert_eq!(missed_vblanks(Duration::from_millis(20), HZ100), 1);
        assert_eq!(missed_vblanks(Duration::from_millis(31), HZ100), 2);
        let p = percentiles(vec![3.0, 1.0, 2.0, 10.0]);
        assert_eq!((p.p50, p.max), (3.0, 10.0));
    }
}
