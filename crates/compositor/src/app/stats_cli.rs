//! `tre --stats [--watch] [--seconds N] [--frames N] [--json]`: hỏi số liệu khung hình của
//! phiên đang chạy qua socket IPC rồi in ra (số liệu ghi ở `domain::stats`).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::time::Duration;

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

/// `tre --stats [--watch] [--seconds N] [--frames N] [--json]`.
pub fn cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u32>().ok());
    let watch = flag("--watch");
    let seconds = value("--seconds").unwrap_or(if watch { 1 } else { 10 });
    let frames = value("--frames").unwrap_or(0);
    let path = ipc::discover_running().ok_or("không tìm thấy phiên TRE đang chạy (socket IPC)")?;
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
        println!("  dựng cảnh      {}   (CPU, gồm chép ảnh)", pct(&o.render_ms));
        println!("  chép ảnh       {}   {:.0} MB/giây   (app vẽ bằng CPU → GPU)", pct(&o.import_ms), o.upload_mb_s);
        println!("  GPU xong sau   {}   (sau khi CPU xong)", pct(&o.gpu_ms));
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
            let gpu = h.gpu_ms.map_or("-".to_string(), |g| format!("{g:.2} ms"));
            println!(
                "  {:6.1} giây trước  {}: hai khung cách {:.1} ms (lỡ {} nhịp), dựng cảnh {:.2} ms (chép ảnh {:.2} ms), GPU {gpu}",
                h.ago, h.output, h.interval_ms, h.missed, h.render_ms, h.import_ms
            );
        }
    }
    if !s.frames.is_empty() {
        println!("Khung gần nhất (mới nhất trước)");
        println!(
            "  {:>9}  {:>9}  {:>9}  {:>8}  {:>8}  {:>9}  {:>9}  {:>5}  ghi chú",
            "trước(ms)", "dựng(ms)", "chép(ms)", "chép(KB)", "GPU(ms)", "hiện(ms)", "nhịp(ms)", "phần tử"
        );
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
                "  {:>9.1}  {:>9.2}  {:>9.2}  {:>8}  {:>8}  {:>9}  {:>9}  {:>5}  {}",
                f.ago_ms,
                f.render_ms,
                f.import_ms,
                f.upload_kb,
                opt(f.gpu_ms),
                opt(f.latency_ms),
                opt(f.interval_ms),
                f.elements,
                note.join(", ")
            );
        }
    }
}
