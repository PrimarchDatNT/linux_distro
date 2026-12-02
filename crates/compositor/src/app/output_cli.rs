//! `tre --output`: xem và đổi chế độ hiển thị, tỉ lệ của màn hình trong phiên đang chạy, như
//! System Settings → Display của KDE (compositor làm ở `state::displays`).
//!
//! ```text
//! tre --output                                     # các màn hình và chế độ của chúng
//! tre --output HDMI-A-1 --mode 3840x2160@30 --scale 2
//! tre --output --mode auto --scale auto            # về tự chọn (khi chỉ cắm một màn hình)
//! ```
//!
//! Đổi chế độ thì phải bấm Enter trong 15 giây để giữ (`--yes`: giữ luôn), không thì màn hình tự
//! quay lại chế độ cũ: phòng khi TV không hiện được chế độ mới. Giữ rồi thì TRE nhớ cho màn hình
//! đó (theo EDID, không theo cổng), lần cắm sau tự dùng lại.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::io::{BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Gửi một lệnh rồi chờ dòng trả lời đọc được bằng `read` (bỏ qua các tin khác compositor gửi, như
/// trạng thái cho thanh bar).
fn ask<T>(stream: &mut UnixStream, lines: &mut ipc::LineBuffer, cmd: &ipc::Command, read: impl Fn(&str) -> Option<T>) -> std::io::Result<T> {
    stream.write_all(ipc::encode(cmd).as_bytes())?;
    let mut buf = [0u8; 65536];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::other("compositor đóng kết nối"));
        }
        if let Some(reply) = lines.push(&buf[..n]).iter().find_map(|l| read(l)) {
            return Ok(reply);
        }
    }
}

/// `tre --output [tên] [--mode …] [--scale …] [--yes] [--json]`.
pub fn cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut name = None;
    let (mut mode, mut scale, mut yes, mut json) = (None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mode" => mode = Some(it.next().ok_or("--mode cần một giá trị, ví dụ 3840x2160@30 hoặc auto")?.clone()),
            "--scale" => scale = Some(it.next().ok_or("--scale cần một giá trị, ví dụ 2, 150% hoặc auto")?.clone()),
            "--yes" | "-y" => yes = true,
            "--json" => json = true,
            other if !other.starts_with('-') && name.is_none() => name = Some(other.to_string()),
            other => return Err(format!("không hiểu tham số {other}").into()),
        }
    }
    let path = ipc::discover_running().ok_or("không tìm thấy phiên TRE đang chạy (socket IPC)")?;
    let mut stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut lines = ipc::LineBuffer::default();

    if mode.is_none() && scale.is_none() {
        let reply = ask(&mut stream, &mut lines, &ipc::Command::Outputs, ipc::decode::<ipc::OutputsReply>)?;
        let outputs: Vec<&ipc::OutputInfo> = reply.outputs.iter().filter(|o| name.as_ref().is_none_or(|n| &o.name == n)).collect();
        if json {
            println!("{}", ipc::encode(&reply).trim_end());
        } else if outputs.is_empty() {
            return Err(format!("không có màn hình {}", name.unwrap_or_default()).into());
        } else {
            outputs.iter().for_each(|o| print_output(o));
            println!("Đổi: tre --output <tên> --mode <rộng>x<cao>[@Hz]|auto --scale <tỉ lệ>|auto");
        }
        return Ok(());
    }

    let cmd = ipc::Command::ConfigureOutput { name, mode, scale };
    let reply = ask(&mut stream, &mut lines, &cmd, ipc::decode::<ipc::ConfigureReply>)?;
    let r = reply.configure;
    if !r.ok {
        return Err(r.message.into());
    }
    println!("{}", r.message);
    let Some(secs) = r.confirm_secs else { return Ok(()) };
    if !yes {
        print!("Màn hình hiện đúng thì bấm Enter để giữ (không bấm: {secs} giây nữa tự quay lại)… ");
        std::io::stdout().flush()?;
        // Đọc Enter ở luồng riêng để còn đếm giờ; hết dòng nhập (không có terminal) thì coi như không giữ.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            if std::io::stdin().lock().read_line(&mut line).is_ok_and(|n| n > 0) {
                let _ = tx.send(());
            }
        });
        // Chừa một giây cho chắc: compositor đếm giờ của nó, quay lại đúng hạn dù lệnh này ra sao.
        if rx.recv_timeout(Duration::from_secs(secs.saturating_sub(1).max(1) as u64)).is_err() {
            println!();
            println!("Không giữ: màn hình quay lại chế độ cũ.");
            return Ok(());
        }
    }
    let reply = ask(&mut stream, &mut lines, &ipc::Command::ConfirmOutput, ipc::decode::<ipc::ConfigureReply>)?;
    if !reply.configure.ok {
        return Err(reply.configure.message.into());
    }
    println!("{}", reply.configure.message);
    Ok(())
}

fn hz(mhz: i32) -> String {
    format!("{:.2}", mhz as f64 / 1000.0)
}

/// Một màn hình: chế độ đang dùng, rồi mỗi độ phân giải một dòng kèm các tần số (`*` là chế độ màn
/// hình đề nghị, `[ ]` là chế độ đang dùng).
fn print_output(o: &ipc::OutputInfo) {
    let label = if o.label.is_empty() { String::new() } else { format!(" {}", o.label) };
    let remembered = if o.remembered { ", TRE đã nhớ thiết lập riêng" } else { "" };
    println!(
        "{}{label}: {}×{} @ {} Hz, tỉ lệ {}, {}×{} mm{remembered}",
        o.name, o.width, o.height, hz(o.refresh_mhz), o.scale, o.physical_mm.0, o.physical_mm.1
    );
    if o.modes.is_empty() {
        println!("  (không đổi được chế độ: compositor đang chạy lồng trong desktop khác)");
        return;
    }
    let mut sizes: Vec<(i32, i32)> = Vec::new();
    for m in &o.modes {
        if !sizes.contains(&(m.width, m.height)) {
            sizes.push((m.width, m.height));
        }
    }
    for (w, h) in sizes {
        let mut rates: Vec<String> = Vec::new();
        for m in o.modes.iter().filter(|m| (m.width, m.height) == (w, h)) {
            let mut r = hz(m.refresh_mhz);
            if m.preferred {
                r.push('*');
            }
            if m.current {
                r = format!("[{r}]");
            }
            // Cùng tần số mà khác thời gian quét (màn hình báo hai lần): chỉ ghi một.
            if !rates.iter().any(|x| x.trim_matches(['[', ']', '*']) == hz(m.refresh_mhz)) {
                rates.push(r);
            }
        }
        println!("  {w}x{h} @ {}", rates.join(" / "));
    }
}
