//! Luồng hỏi compositor: mỗi [`EVERY`] gửi lệnh IPC `trace` với số thứ tự lớn nhất đã nhận, nhận
//! phần mới rồi chuyển cho vòng lặp sự kiện. Compositor trả mỗi lần một ít (không làm nghẽn vòng lặp
//! của nó); còn thì hỏi tiếp ngay. Tạm dừng thì thôi hỏi, nhưng vẫn đọc tin trạng thái để không bị
//! ngắt. Mất kết nối (compositor khởi động lại…) thì thử lại mỗi giây; kết nối lại thì bắt đầu từ
//! đầu (số thứ tự của compositor mới đếm lại).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Hỏi 4 lần mỗi giây: cửa sổ vẽ lại tối đa chừng đó (ít ảnh hưởng tới chính số liệu đang đo).
const EVERY: Duration = Duration::from_millis(250);

pub enum Msg {
    /// Vừa kết nối (lại): bỏ dữ liệu cũ.
    Connected,
    Trace(ipc::Trace),
    /// Mất kết nối, kèm lý do.
    Lost(String),
}

pub fn spawn(send: impl Fn(Msg) -> bool + Send + 'static, paused: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new().name("trace-poll".into()).spawn(move || {
        loop {
            let why = match session(&send, &paused) {
                Ok(()) => return,
                Err(e) => e,
            };
            if !send(Msg::Lost(why)) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    if let Err(e) = spawned {
        eprintln!("Không mở được luồng hỏi compositor: {e}");
    }
}

/// Một lần kết nối. `Ok`: cửa sổ đã đóng (không gửi được nữa); `Err`: lý do mất kết nối.
fn session(send: &impl Fn(Msg) -> bool, paused: &AtomicBool) -> Result<(), String> {
    let path = ipc::discover_running().ok_or("Not connected: no TRE session found")?;
    let mut stream = UnixStream::connect(&path).map_err(|e| format!("Not connected: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    if !send(Msg::Connected) {
        return Ok(());
    }
    let mut lines = ipc::LineBuffer::default();
    let (mut frame, mut commit) = (0u64, 0u64);
    let mut answered = false;
    loop {
        if paused.load(Ordering::Relaxed) {
            // Vẫn đọc (rồi bỏ) tin trạng thái compositor gửi: client để đầy bộ đệm thì bị ngắt.
            drain(&mut stream, &mut lines).map_err(|e| format!("Lost the connection to TRE: {e}"))?;
            continue;
        }
        let trace = ask(&mut stream, &mut lines, frame, commit).map_err(|e| {
            let timed_out = matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
            if timed_out && !answered {
                // Compositor cũ không biết lệnh `trace` nên im lặng.
                "TRE didn't answer: needs TRE 0.26 or newer (log out and back in after updating)".to_string()
            } else {
                format!("Lost the connection to TRE: {e}")
            }
        })?;
        answered = true;
        frame = trace.frames.last().map_or(frame, |f| f.seq);
        commit = trace.commits.last().map_or(commit, |c| c.seq);
        let more = trace.more;
        if !send(Msg::Trace(trace)) {
            return Ok(());
        }
        if !more {
            std::thread::sleep(EVERY);
        }
    }
}

/// Đọc và bỏ những gì compositor gửi trong khoảng 100 ms.
fn drain(stream: &mut UnixStream, lines: &mut ipc::LineBuffer) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut buf = [0u8; 16 * 1024];
    let read = stream.read(&mut buf);
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    match read {
        Ok(0) => Err(std::io::Error::other("compositor closed the connection")),
        Ok(n) => {
            lines.push(&buf[..n]);
            Ok(())
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Gửi lệnh `trace`, đọc tới khi có câu trả lời (bỏ qua tin trạng thái compositor gửi cho mọi client).
fn ask(stream: &mut UnixStream, lines: &mut ipc::LineBuffer, frame: u64, commit: u64) -> std::io::Result<ipc::Trace> {
    stream.write_all(ipc::encode(&ipc::Command::Trace { frame, commit }).as_bytes())?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::other("compositor closed the connection"));
        }
        for line in lines.push(&buf[..n]) {
            if let Some(reply) = ipc::decode::<ipc::TraceReply>(&line) {
                return Ok(reply.trace);
            }
        }
    }
}
