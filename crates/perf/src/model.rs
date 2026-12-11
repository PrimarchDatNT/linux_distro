//! Dữ liệu của `tre-perf`: khung hình và lần app vẽ (commit) nhận từ compositor (lệnh IPC `trace`),
//! giữ [`KEEP_SECONDS`] giây gần nhất. Các phép tính cho biểu đồ (gộp theo cột điểm ảnh, số khung
//! mỗi giây, tóm tắt, khung gần con trỏ) đều thuần, chạy mọi OS, có test.
//!
//! Thời gian tính bằng giây theo đồng hồ của compositor (gốc: lúc compositor chạy), như trong
//! [`ipc::Trace`].

use std::collections::{HashMap, VecDeque};

use ipc::{Trace, TraceCommit, TraceFrame, TraceWindow};

/// Giữ chừng này giây gần nhất (khung nhìn dài nhất là 30 giây; phần còn lại để lưu ra tệp).
pub const KEEP_SECONDS: f64 = 60.0;

#[derive(Default, Debug)]
pub struct Timeline {
    pub outputs: Vec<String>,
    /// Theo số thứ tự (gần như theo thời gian).
    pub frames: VecDeque<TraceFrame>,
    pub commits: VecDeque<TraceCommit>,
    /// Tên app của cửa sổ, giữ cả sau khi cửa sổ đóng.
    pub windows: HashMap<u64, TraceWindow>,
    /// Giờ của compositor ở lần trả lời gần nhất.
    pub now: f64,
}

/// Một cột điểm ảnh của biểu đồ: giá trị lớn nhất của các khung bắt đầu trong khoảng thời gian của
/// cột; riêng khoảng cách giữa hai khung phủ cả đoạn từ khung trước tới khung đó (diện tích là thời gian).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    /// Khung đưa lên màn hình.
    pub presented: u32,
    /// Khung đưa lên sau lúc rảnh (không có khoảng cách tới khung trước).
    pub after_idle: bool,
    pub interval: Option<f32>,
    pub missed: u32,
    /// CPU dựng cảnh, gồm chép ảnh (ms).
    pub render: Option<f32>,
    /// Phần chép ảnh của app lên GPU (ms; chỉ khung có chép).
    pub import: Option<f32>,
    /// CPU rồi tới lúc GPU vẽ xong (ms; chỉ khung đo được GPU).
    pub busy: Option<f32>,
    pub latency: Option<f32>,
}

/// Số liệu tóm tắt trong một khoảng thời gian.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub presented: u32,
    pub fps: f32,
    pub missed: u32,
    pub refresh_ms: f32,
    pub interval_p95: Option<f32>,
    pub render_p95: Option<f32>,
    /// Chép ảnh lên GPU, chỉ các khung có chép.
    pub import_p95: Option<f32>,
    pub gpu_p95: Option<f32>,
    pub latency_p95: Option<f32>,
    /// Phần trăm khung dùng con trỏ phần cứng.
    pub cursor_plane_pct: Option<f32>,
    pub direct: u32,
}

/// Một app trong khoảng thời gian: vẽ bao nhiêu lần, và cột nào có lần vẽ.
#[derive(Clone, Debug, PartialEq)]
pub struct AppRow {
    pub window: u64,
    pub name: String,
    pub pid: Option<u32>,
    pub commits: u32,
    pub ticks: Vec<bool>,
}

impl Timeline {
    /// Thêm một lần trả lời của compositor.
    pub fn apply(&mut self, t: Trace) {
        if !t.outputs.is_empty() {
            self.outputs = t.outputs;
        }
        let last_frame = self.frames.back().map_or(0, |f| f.seq);
        self.frames.extend(t.frames.into_iter().filter(|f| f.seq > last_frame));
        let last_commit = self.commits.back().map_or(0, |c| c.seq);
        self.commits.extend(t.commits.into_iter().filter(|c| c.seq > last_commit));
        for w in t.windows {
            self.windows.insert(w.id, w);
        }
        self.now = self.now.max(t.now);
        self.trim();
    }

    /// Bỏ hết (kết nối lại với compositor: số thứ tự đếm lại từ đầu).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn trim(&mut self) {
        let from = self.now - KEEP_SECONDS;
        while self.frames.front().is_some_and(|f| f.t < from) {
            self.frames.pop_front();
        }
        while self.commits.front().is_some_and(|c| c.t < from) {
            self.commits.pop_front();
        }
    }

    /// Màn hình mặc định: màn hình có nhiều khung đưa lên nhất trong `span` giây gần nhất.
    pub fn busiest_output(&self, span: f64) -> u8 {
        let from = self.now - span;
        let mut counts: HashMap<u8, u32> = HashMap::new();
        for f in self.frames.iter().filter(|f| f.queued && f.t >= from) {
            *counts.entry(f.output).or_default() += 1;
        }
        counts.into_iter().max_by_key(|&(o, n)| (n, std::cmp::Reverse(o))).map_or(0, |(o, _)| o)
    }

    fn frames_in(&self, output: u8, from: f64, to: f64) -> impl Iterator<Item = &TraceFrame> {
        self.frames.iter().filter(move |f| f.output == output && f.t >= from && f.t < to)
    }

    /// Gộp các khung của màn hình `output` trong [`from`, `to`) vào `n` cột bằng nhau.
    pub fn columns(&self, output: u8, from: f64, to: f64, n: usize) -> Vec<Column> {
        let mut cols = vec![Column::default(); n];
        if n == 0 || to <= from {
            return cols;
        }
        let max = |a: Option<f32>, b: Option<f32>| match (a, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        for f in self.frames_in(output, from, to) {
            let at = column_of(f.t, from, to, n);
            let c = &mut cols[at];
            c.render = max(c.render, Some(f.render_ms));
            c.import = max(c.import, (f.upload_kb > 0).then_some(f.import_ms));
            c.busy = max(c.busy, f.gpu_ms.map(|g| f.render_ms + g));
            if !f.queued {
                continue;
            }
            c.presented += 1;
            c.after_idle |= f.interval_ms.is_none();
            c.latency = max(c.latency, f.latency_ms);
            if let Some(iv) = f.interval_ms {
                let start = column_of((f.t - iv as f64 / 1000.0).max(from), from, to, n);
                for c in &mut cols[start..=at] {
                    c.interval = max(c.interval, Some(iv));
                    c.missed = c.missed.max(f.missed);
                }
            }
        }
        cols
    }

    /// Số khung đưa lên trong từng giây, tính lùi từ `to` (giây cuối kết thúc ở `to`), cũ trước.
    pub fn fps_per_second(&self, output: u8, from: f64, to: f64) -> Vec<u32> {
        let seconds = (to - from).ceil().max(0.0) as usize;
        let mut out = vec![0; seconds];
        for f in self.frames_in(output, from, to).filter(|f| f.queued) {
            let back = ((to - f.t) as usize).min(seconds.saturating_sub(1));
            out[seconds - 1 - back] += 1;
        }
        out
    }

    pub fn summary(&self, output: u8, from: f64, to: f64) -> Summary {
        let mine: Vec<&TraceFrame> = self.frames_in(output, from, to).collect();
        let queued: Vec<&&TraceFrame> = mine.iter().filter(|f| f.queued).collect();
        let span = (to - from).max(1e-3);
        let p95 = |v: Vec<f32>| percentile(v, 0.95);
        Summary {
            presented: queued.len() as u32,
            fps: (queued.len() as f64 / span) as f32,
            missed: queued.iter().map(|f| f.missed).sum(),
            refresh_ms: mine.iter().map(|f| f.refresh_ms).fold(0.0, f32::max),
            interval_p95: p95(queued.iter().filter_map(|f| f.interval_ms).collect()),
            render_p95: p95(mine.iter().map(|f| f.render_ms).collect()),
            import_p95: p95(mine.iter().filter(|f| f.upload_kb > 0).map(|f| f.import_ms).collect()),
            gpu_p95: p95(mine.iter().filter_map(|f| f.gpu_ms).collect()),
            latency_p95: p95(queued.iter().filter_map(|f| f.latency_ms).collect()),
            cursor_plane_pct: (!queued.is_empty()).then(|| queued.iter().filter(|f| f.cursor_plane).count() as f32 * 100.0 / queued.len() as f32),
            direct: queued.iter().filter(|f| f.direct).count() as u32,
        }
    }

    /// Chu kỳ làm mới gần nhất của màn hình `output` (ms), 0 nếu chưa có khung nào.
    pub fn refresh_ms(&self, output: u8) -> f32 {
        self.frames.iter().rev().find(|f| f.output == output).map_or(0.0, |f| f.refresh_ms)
    }

    /// App có vẽ trong [`from`, `to`), vẽ nhiều trước; `ticks`: cột (trong `n` cột) có lần vẽ.
    pub fn apps(&self, from: f64, to: f64, n: usize) -> Vec<AppRow> {
        let mut rows: Vec<AppRow> = Vec::new();
        for c in self.commits.iter().filter(|c| c.t >= from && c.t < to) {
            let i = match rows.iter().position(|r| r.window == c.window) {
                Some(i) => i,
                None => {
                    let (name, pid) = self.windows.get(&c.window).map_or((format!("window {}", c.window), None), |w| (w.app_id.clone(), w.pid));
                    rows.push(AppRow { window: c.window, name, pid, commits: 0, ticks: vec![false; n] });
                    rows.len() - 1
                }
            };
            rows[i].commits += 1;
            if n > 0 && to > from {
                rows[i].ticks[column_of(c.t, from, to, n)] = true;
            }
        }
        rows.sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.name.cmp(&b.name)));
        rows
    }

    /// Khung đưa lên của màn hình `output` bắt đầu gần `t` nhất, trong vòng `within` giây.
    pub fn nearest_frame(&self, output: u8, t: f64, within: f64) -> Option<&TraceFrame> {
        self.frames
            .iter()
            .filter(|f| f.output == output && f.queued && (f.t - t).abs() <= within)
            .min_by(|a, b| (a.t - t).abs().total_cmp(&(b.t - t).abs()))
    }

    /// App vẽ trong [`from`, `to`): tên và số lần, nhiều trước.
    pub fn commits_between(&self, from: f64, to: f64) -> Vec<(String, u32)> {
        self.apps(from, to, 0).into_iter().map(|r| (r.name, r.commits)).collect()
    }

    /// Mọi thứ đang giữ, dạng lưu ra tệp (cùng định dạng với trả lời của lệnh `trace`).
    pub fn to_trace(&self) -> Trace {
        let mut ids: Vec<u64> = self.commits.iter().map(|c| c.window).collect();
        ids.sort_unstable();
        ids.dedup();
        Trace {
            now: self.now,
            outputs: self.outputs.clone(),
            frames: self.frames.iter().cloned().collect(),
            commits: self.commits.iter().cloned().collect(),
            windows: ids.iter().filter_map(|id| self.windows.get(id).cloned()).collect(),
            more: false,
        }
    }
}

/// Cột (trong `n` cột chia đều [`from`, `to`)) chứa thời điểm `t`.
pub fn column_of(t: f64, from: f64, to: f64, n: usize) -> usize {
    (((t - from) / (to - from) * n as f64).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

fn percentile(mut v: Vec<f32>, q: f64) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[((v.len() - 1) as f64 * q).round() as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u64, t: f64, interval: Option<f32>, missed: u32) -> TraceFrame {
        TraceFrame {
            seq,
            output: 0,
            t,
            refresh_ms: 16.7,
            render_ms: 0.5,
            queued: true,
            cursor_plane: true,
            elements: 3,
            latency_ms: Some(6.0),
            interval_ms: interval,
            missed,
            ..Default::default()
        }
    }

    fn sample() -> Timeline {
        let mut tl = Timeline::default();
        let frames = (1..=120).map(|i| frame(i, i as f64 / 60.0, (i > 1).then_some(16.7), 0)).collect();
        let commits = (1..=40).map(|i| TraceCommit { seq: i, t: i as f64 / 20.0, window: 7 }).collect();
        tl.apply(Trace {
            now: 2.0,
            outputs: vec!["HDMI-A-1".into()],
            frames,
            commits,
            windows: vec![TraceWindow { id: 7, app_id: "slack".into(), pid: Some(42) }],
            more: false,
        });
        tl
    }

    #[test]
    fn apply_appends_new_items_and_trims_old_ones() {
        let mut tl = sample();
        assert_eq!((tl.frames.len(), tl.commits.len()), (120, 40));
        // Gửi lại mục đã có (số thứ tự không lớn hơn): bỏ qua.
        tl.apply(Trace { now: 2.0, frames: vec![frame(120, 2.0, None, 0)], ..Default::default() });
        assert_eq!(tl.frames.len(), 120);
        assert_eq!(tl.outputs, ["HDMI-A-1"], "danh sách màn hình rỗng thì giữ cái cũ");
        tl.apply(Trace { now: KEEP_SECONDS + 1.5, frames: vec![frame(121, KEEP_SECONDS + 1.5, None, 0)], ..Default::default() });
        assert!(tl.frames.iter().all(|f| f.t >= 1.5), "bỏ khung quá {KEEP_SECONDS} giây");
        assert_eq!(tl.commits.front().unwrap().t, 1.5);
        assert_eq!(tl.windows[&7].app_id, "slack", "tên app vẫn giữ");
    }

    #[test]
    fn columns_keep_the_worst_frame() {
        let mut tl = sample();
        tl.apply(Trace { now: 2.2, frames: vec![frame(121, 2.1, Some(33.4), 1)], ..Default::default() });
        let cols = tl.columns(0, 0.0, 2.2, 22);
        assert_eq!(cols.len(), 22);
        assert_eq!(cols[21].missed, 1);
        assert_eq!(cols[21].interval, Some(33.4));
        assert_eq!((cols[20].interval, cols[20].missed), (Some(33.4), 1), "phủ cả đoạn từ khung trước");
        assert_eq!((cols[19].interval, cols[19].missed), (Some(16.7), 0));
        assert_eq!(cols[5].interval, Some(16.7));
        assert!(cols[0].after_idle, "khung đầu tiên sau lúc rảnh");
        assert_eq!(cols.iter().map(|c| c.presented).sum::<u32>(), 121);
        assert!(tl.columns(1, 0.0, 2.2, 10).iter().all(|c| c.presented == 0), "màn hình khác");
    }

    #[test]
    fn uploads_and_gpu_time_in_columns_and_summary() {
        let mut tl = sample();
        assert_eq!((tl.columns(0, 0.0, 2.0, 4)[0].import, tl.columns(0, 0.0, 2.0, 4)[0].busy), (None, None), "khung cũ không có số này");
        let mut big = frame(121, 2.05, Some(16.7), 0);
        (big.render_ms, big.import_ms, big.upload_kb, big.gpu_ms) = (6.0, 4.5, 32_400, Some(1.5));
        let mut small = frame(122, 2.07, Some(16.7), 0);
        (small.import_ms, small.gpu_ms) = (0.01, Some(0.4));
        tl.apply(Trace { now: 2.1, frames: vec![big, small], ..Default::default() });
        let cols = tl.columns(0, 2.0, 2.1, 1);
        assert_eq!((cols[0].render, cols[0].import, cols[0].busy), (Some(6.0), Some(4.5), Some(7.5)));
        let s = tl.summary(0, 2.0, 2.1);
        assert_eq!(s.import_p95, Some(4.5), "khung không chép không tính");
        assert_eq!(s.gpu_p95, Some(1.5));
    }

    #[test]
    fn fps_summary_and_apps() {
        let tl = sample();
        // Giây đầu: t = 1/60 … 60/60 (t = 1.0 cách mép phải đúng 1 giây); giây cuối: 61/60 … 119/60
        // (khung t = 2.0 nằm ngoài [from, to)).
        assert_eq!(tl.fps_per_second(0, 0.0, 2.0), vec![60, 59]);
        let s = tl.summary(0, 1.0, 2.0);
        assert_eq!(s.presented, 60, "t = 60/60 … 119/60");
        assert!((s.fps - 60.0).abs() < 0.01);
        assert_eq!(s.missed, 0);
        assert_eq!(s.interval_p95, Some(16.7));
        assert_eq!(s.cursor_plane_pct, Some(100.0));
        let apps = tl.apps(0.0, 2.0, 4);
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].name.as_str(), apps[0].pid, apps[0].commits), ("slack", Some(42), 39));
        assert_eq!(apps[0].ticks, [true; 4]);
        assert_eq!(tl.commits_between(1.0, 1.2), [("slack".to_string(), 4)]);
        assert_eq!(tl.busiest_output(10.0), 0);
        assert_eq!(tl.refresh_ms(0), 16.7);
    }

    #[test]
    fn nearest_frame_and_saved_trace() {
        let tl = sample();
        assert_eq!(tl.nearest_frame(0, 1.004, 0.05).map(|f| f.seq), Some(60));
        assert!(tl.nearest_frame(0, 30.0, 0.05).is_none());
        let saved = tl.to_trace();
        assert_eq!((saved.frames.len(), saved.commits.len(), saved.windows.len()), (120, 40, 1));
        // Đọc lại từ JSON (serde_json có thể lệch 1 ULP ở số f64).
        let back = ipc::decode::<Trace>(&ipc::encode(&saved)).unwrap();
        assert_eq!(back.frames.len(), saved.frames.len());
        assert!(back.frames.iter().zip(&saved.frames).all(|(a, b)| a.seq == b.seq && (a.t - b.t).abs() < 1e-9 && a.interval_ms == b.interval_ms));
        assert_eq!((back.commits.len(), &back.windows), (40, &saved.windows));
        assert_eq!(column_of(5.0, 0.0, 10.0, 10), 5);
        assert_eq!(column_of(10.0, 0.0, 10.0, 10), 9, "mép phải vào cột cuối");
        assert_eq!(column_of(-1.0, 0.0, 10.0, 10), 0);
    }
}
