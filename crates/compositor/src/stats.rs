//! Số liệu hiệu năng của compositor: luôn ghi, gần như không tốn gì; chỉ tính khi có người hỏi.
//!
//! Mỗi lần vẽ một màn hình chỉ ghi vài mốc thời gian (`Instant::now()` đọc qua vDSO, không có
//! lời gọi hệ thống) vào một bộ đệm vòng cấp sẵn ~20 giây (`CAPACITY` khung): không cấp phát,
//! không ghi file. Mỗi lần app commit chỉ tăng một bộ đếm. Khi hỏi (`linux-distro --stats`, lệnh
//! IPC `stats`) compositor mới tính phân vị, số nhịp lỡ, app nào vẽ nhiều, rồi trả qua socket IPC.
//!
//! "Lỡ nhịp": khi compositor đang vẽ liên tục (bắt đầu vẽ trong vòng một chu kỳ sau lần hiện
//! trước), hai khung liên tiếp cách nhau quá 1,5 chu kỳ làm mới. Lúc máy rảnh, khung cách xa là
//! bình thường (chỉ vẽ khi có thay đổi), không tính. Giật nặng (lỡ từ 2 nhịp) ghi một dòng vào
//! session.log, tối đa một dòng mỗi 5 giây.
//!
//! Phần đầu (ghi, tính) không phụ thuộc Smithay, có test. Phần cuối là lệnh `--stats`.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Số khung nhớ được: ~20 giây ở 100 Hz.
const CAPACITY: usize = 2048;
/// Số lần giật nhớ được.
const HITCHES: usize = 20;
/// Ghi giật nặng vào log tối đa một lần mỗi chừng này.
const HITCH_LOG_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct Frame {
    seq: u64,
    output: u8,
    at: Instant,
    render: Duration,
    refresh: Duration,
    queued: bool,
    direct: bool,
    cursor_plane: bool,
    elements: u32,
    latency: Option<Duration>,
    interval: Option<Duration>,
}

#[derive(Clone, Copy, Debug)]
struct HitchRec {
    at: Instant,
    output: u8,
    interval: Duration,
    render: Duration,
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
        let continuous = prev_vblank.is_some_and(|v| r.started.saturating_duration_since(v) < r.refresh);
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
        let rec = HitchRec { at: frame.at, output: frame.output, interval, render: frame.render, missed };
        if self.hitches.len() == HITCHES {
            self.hitches.pop_front();
        }
        self.hitches.push_back(rec);
        if missed >= 2 && self.last_log.is_none_or(|t| now.saturating_duration_since(t) >= HITCH_LOG_EVERY) {
            self.last_log = Some(now);
            eprintln!(
                "Giật hình {}: hai khung cách {:.1} ms (lỡ {missed} nhịp ở {:.0} Hz), dựng cảnh {:.2} ms (linux-distro --stats để xem thêm)",
                self.outputs[rec.output as usize],
                ms(interval),
                1.0 / frame.refresh.as_secs_f64(),
                ms(rec.render),
            );
        }
    }

    /// App (cửa sổ `id`) vừa commit.
    pub fn commit(&mut self, id: u64) {
        *self.commits.entry(id).or_insert(0) += 1;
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

// ----- lệnh `linux-distro --stats` -----

/// Tìm socket IPC của phiên đang chạy: `LINUX_DISTRO_SOCKET`, không có thì socket mới nhất trong
/// `$XDG_RUNTIME_DIR`.
fn find_socket() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os(ipc::ENV).map(std::path::PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("linux-distro-") && e.file_name().to_string_lossy().ends_with(".sock"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Hỏi compositor một lần.
fn ask(stream: &mut std::os::unix::net::UnixStream, lines: &mut ipc::LineBuffer, seconds: u32, frames: u32) -> std::io::Result<ipc::Stats> {
    use std::io::{Read, Write};
    stream.write_all(ipc::encode(&ipc::Command::Stats { seconds, frames }).as_bytes())?;
    let mut buf = [0u8; 65536];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::other("compositor đóng kết nối"));
        }
        for line in lines.push(&buf[..n]) {
            if let Some(reply) = ipc::decode::<ipc::StatsReply>(&line) {
                return Ok(reply.stats);
            }
        }
    }
}

/// `linux-distro --stats [--watch] [--seconds N] [--frames N] [--json]`.
pub fn cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u32>().ok());
    let watch = flag("--watch");
    let seconds = value("--seconds").unwrap_or(if watch { 1 } else { 10 });
    let frames = value("--frames").unwrap_or(0);
    let path = find_socket().ok_or("không tìm thấy phiên linux-distro đang chạy (socket IPC)")?;
    let mut stream = std::os::unix::net::UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut lines = ipc::LineBuffer::default();
    if flag("--json") {
        let s = ask(&mut stream, &mut lines, seconds, frames)?;
        println!("{}", ipc::encode(&ipc::StatsReply { stats: s }).trim_end());
        return Ok(());
    }
    // Tốc độ vẽ của app tính từ hai lần hỏi cách nhau một giây.
    let mut prev = ask(&mut stream, &mut lines, seconds, 0)?;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let cur = ask(&mut stream, &mut lines, seconds, frames)?;
        if watch {
            print!("\x1b[2J\x1b[H");
        }
        print_report(&cur, &prev);
        if !watch {
            return Ok(());
        }
        prev = cur;
    }
}

fn pct(p: &ipc::Percentiles) -> String {
    format!("p50 {:6.2}  p95 {:6.2}  p99 {:6.2}  max {:6.2} ms", p.p50, p.p95, p.p99, p.max)
}

fn print_report(s: &ipc::Stats, prev: &ipc::Stats) {
    for o in &s.outputs {
        let per_sec = o.presented as f32 / s.seconds.max(0.001);
        println!("Màn hình {} — {:.0} Hz, {:.0} giây gần nhất", o.name, o.refresh_hz, s.seconds);
        println!(
            "  khung đưa lên  {} ({per_sec:.1}/giây)   vẽ mà không đổi gì {}   direct scanout {}   con trỏ phần cứng {}/{}",
            o.presented, o.empty, o.direct, o.cursor_plane, o.presented
        );
        println!("  lỡ nhịp        {} nhịp", o.missed);
        println!("  dựng cảnh      {}", pct(&o.render_ms));
        println!("  đưa lên → hiện {}", pct(&o.latency_ms));
        println!("  nhịp khung     {}   (khi vẽ liên tục)", pct(&o.interval_ms));
    }
    let dt = (s.uptime - prev.uptime).max(0.001);
    let mut rates: Vec<(f64, &ipc::AppCommits)> = s
        .commits
        .iter()
        .map(|c| {
            let before = prev.commits.iter().find(|p| p.id == c.id).map_or(c.commits, |p| p.commits);
            (c.commits.saturating_sub(before) as f64 / dt, c)
        })
        .filter(|(r, _)| *r > 0.0)
        .collect();
    rates.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("App vẽ lại (lần/giây, trong giây vừa qua)");
    if rates.is_empty() {
        println!("  (không app nào vẽ)");
    }
    for (rate, c) in rates.iter().take(8) {
        let pid = c.pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
        println!("  {:<40} {rate:6.1}", format!("{}{pid}", if c.app_id.is_empty() { "?" } else { &c.app_id }));
    }
    if !s.hitches.is_empty() {
        println!("Giật gần đây (lỡ nhịp khi đang vẽ liên tục)");
        for h in s.hitches.iter().take(8) {
            println!(
                "  {:6.1} giây trước  {}: hai khung cách {:.1} ms (lỡ {} nhịp), dựng cảnh {:.2} ms",
                h.ago, h.output, h.interval_ms, h.missed, h.render_ms
            );
        }
    }
    if !s.frames.is_empty() {
        println!("Khung gần nhất (mới nhất trước)");
        println!("  {:>9}  {:>9}  {:>9}  {:>9}  {:>5}  ghi chú", "trước(ms)", "dựng(ms)", "hiện(ms)", "nhịp(ms)", "phần tử");
        for f in &s.frames {
            let opt = |v: Option<f32>| v.map_or("-".to_string(), |x| format!("{x:.2}"));
            let mut note = Vec::new();
            if !f.queued {
                note.push("không đổi");
            }
            if f.direct {
                note.push("direct scanout");
            }
            if f.cursor_plane {
                note.push("con trỏ phần cứng");
            }
            println!(
                "  {:>9.1}  {:>9.2}  {:>9}  {:>9}  {:>5}  {}",
                f.ago_ms,
                f.render_ms,
                opt(f.latency_ms),
                opt(f.interval_ms),
                f.elements,
                note.join(", ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ100: Duration = Duration::from_millis(10);

    fn frame(st: &mut FrameStats, t0: Instant, start_ms: u64, render_ms: u64, queued: bool, prev: Option<Instant>) -> Option<Pending> {
        let started = t0 + Duration::from_millis(start_ms);
        let r = Rendered {
            started,
            done: started + Duration::from_millis(render_ms),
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
            let r = Rendered { started: at, done: Instant::now(), refresh: HZ100, queued: true, direct: false, cursor_plane: true, elements: 8 };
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
    fn missed_vblank_math() {
        assert_eq!(missed_vblanks(Duration::from_millis(10), HZ100), 0);
        assert_eq!(missed_vblanks(Duration::from_millis(14), HZ100), 0);
        assert_eq!(missed_vblanks(Duration::from_millis(20), HZ100), 1);
        assert_eq!(missed_vblanks(Duration::from_millis(31), HZ100), 2);
        let p = percentiles(vec![3.0, 1.0, 2.0, 10.0]);
        assert_eq!((p.p50, p.max), (3.0, 10.0));
    }
}
