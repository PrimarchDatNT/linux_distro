//! Bàn phím và chuột ảo để điều khiển compositor khi chạy thử trong sway không màn hình.
//!
//! wtype không dùng được: nó tự tạo bảng phím riêng, còn compositor chạy lồng đọc mã phím thô
//! theo bảng phím US của chính nó nên hiểu sai phím. Công cụ này gửi mã phím evdev thật kèm bảng
//! phím US chuẩn (zwp_virtual_keyboard_v1), giống một bàn phím vật lý; chuột ảo dùng
//! zwlr_virtual_pointer_v1 (sway không màn hình không có thiết bị chuột nào).
//!
//! ```sh
//! vkbd alt+3 alt+shift+Left     # gõ tổ hợp phím rồi thoát
//! vkbd type:abc123              # gõ chữ rồi thoát
//! vkbd daemon FIFO              # chạy nền, nhận lệnh từng dòng từ FIFO:
//!                               #   move X Y | down [right|middle] | up [right|middle] | scroll N
//!                               #   | key TỔ_HỢP… | keydown PHÍM | keyup PHÍM | quit
//! ```
//!
//! Bảng phím đọc từ `$VKBD_KEYMAP`, mặc định `~/us.xkb` (`xkbcli compile-keymap --layout us`).

use std::io::Write;
use std::os::fd::AsFd;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

struct S;

/// Các đối tượng ở đây không có sự kiện nào cần xử lý.
macro_rules! ignore_events {
    ($($ty:ty: $data:ty),* $(,)?) => {
        $(impl Dispatch<$ty, $data> for S {
            fn event(_: &mut Self, _: &$ty, _: <$ty as Proxy>::Event, _: &$data, _: &Connection, _: &QueueHandle<Self>) {}
        })*
    };
}

ignore_events!(
    wl_registry::WlRegistry: GlobalListContents,
    wl_seat::WlSeat: (),
    ZwpVirtualKeyboardManagerV1: (),
    ZwpVirtualKeyboardV1: (),
    ZwlrVirtualPointerManagerV1: (),
    ZwlrVirtualPointerV1: (),
);

/// Mã phím evdev của một phím, và có cần giữ Shift không (chữ hoa, ký tự trên).
fn code(name: &str) -> Option<(u32, bool)> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let lower = c.to_ascii_lowercase();
        for (start, row) in [(16u32, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")] {
            if let Some(i) = row.find(lower) {
                return Some((start + i as u32, c.is_ascii_uppercase()));
            }
        }
        if let Some(d) = "1234567890".find(c) {
            return Some((2 + d as u32, false));
        }
        return Some(match c {
            ' ' => (57, false),
            '-' => (12, false),
            '=' => (13, false),
            '.' => (52, false),
            '/' => (53, false),
            '_' => (12, true),
            '+' => (13, true),
            _ => return None,
        });
    }
    let code = match name {
        "Return" | "Enter" => 28,
        "Escape" | "Esc" => 1,
        "BackSpace" => 14,
        "Tab" => 15,
        "space" => 57,
        "Left" => 105,
        "Right" => 106,
        "Up" => 103,
        "Down" => 108,
        "equal" => 13,
        "minus" => 12,
        // Phím âm lượng, độ sáng, phát nhạc (mã evdev trong linux/input-event-codes.h).
        "XF86AudioMute" => 113,
        "XF86AudioLowerVolume" => 114,
        "XF86AudioRaiseVolume" => 115,
        "XF86MonBrightnessDown" => 224,
        "XF86MonBrightnessUp" => 225,
        "XF86AudioMicMute" => 248,
        "Super_L" => 125,
        // Để giữ phím bổ trợ bằng keydown/keyup, ví dụ giữ Alt bấm Tab nhiều lần.
        "Alt_L" => 56,
        "Shift_L" => 42,
        "Control_L" => 29,
        "XF86AudioNext" => 163,
        "XF86AudioPlay" => 164,
        "XF86AudioPrev" => 165,
        "XF86AudioStop" => 166,
        "XF86AudioRewind" => 168,
        "XF86AudioPause" => 201,
        "XF86AudioForward" => 208,
        _ => return None,
    };
    Some((code, false))
}

/// Gõ một tổ hợp như `alt+shift+Left`: nhấn các phím bổ trợ, nhấn và thả phím chính, thả bổ trợ.
fn send_chord(kb: &ZwpVirtualKeyboardV1, chord: &str, t: &mut u32) {
    let mut send = |key: u32, down: bool| {
        kb.key(*t, key, down as u32);
        *t += 10;
    };
    let parts: Vec<&str> = if chord.len() > 1 { chord.split('+').collect() } else { vec![chord] };
    let (key, rest) = parts.split_last().expect("tổ hợp phím rỗng");
    let (code, need_shift) = code(key).unwrap_or_else(|| panic!("không biết phím {key}"));
    let mut mods: Vec<(u32, u32)> = rest
        .iter()
        .map(|m| match *m {
            "shift" => (42, 1),
            "ctrl" => (29, 4),
            "alt" => (56, 8),
            "super" => (125, 64),
            other => panic!("không biết phím bổ trợ {other}"),
        })
        .collect();
    if need_shift && !mods.iter().any(|m| m.0 == 42) {
        mods.push((42, 1));
    }
    let mut mask = 0;
    for (c, m) in &mods {
        send(*c, true);
        mask |= m;
        kb.modifiers(mask, 0, 0, 0);
    }
    send(code, true);
    send(code, false);
    for (c, m) in mods.iter().rev() {
        send(*c, false);
        mask &= !m;
        kb.modifiers(mask, 0, 0, 0);
    }
}

fn main() {
    let home = std::env::var("HOME").unwrap_or_default();
    let keymap_path = std::env::var("VKBD_KEYMAP").unwrap_or_else(|_| format!("{home}/us.xkb"));
    let keymap = std::fs::read(&keymap_path)
        .unwrap_or_else(|e| panic!("không đọc được bảng phím {keymap_path}: {e} (xkbcli compile-keymap --layout us)"));
    let conn = Connection::connect_to_env().expect("kết nối Wayland");
    let (globals, mut queue) = registry_queue_init::<S>(&conn).expect("registry");
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");
    let mgr: ZwpVirtualKeyboardManagerV1 = globals.bind(&qh, 1..=1, ()).expect("virtual keyboard manager");
    let kb = mgr.create_virtual_keyboard(&seat, &qh, ());

    // Bảng phím gửi qua một file (giao thức cần fd), kết thúc bằng byte 0.
    let path = format!("{}/vkbd-keymap-{}", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into()), std::process::id());
    let mut f = std::fs::File::create(&path).expect("tạo file bảng phím");
    f.write_all(&keymap).and_then(|_| f.write_all(&[0])).expect("ghi bảng phím");
    drop(f);
    let f = std::fs::File::open(&path).expect("mở file bảng phím");
    kb.keymap(1, f.as_fd(), keymap.len() as u32 + 1);
    kb.modifiers(0, 0, 0, 0);
    queue.roundtrip(&mut S).expect("roundtrip");
    let _ = std::fs::remove_file(&path);
    // Đợi sway và app nhận bảng phím mới, không thì phím đầu tiên bị mất.
    std::thread::sleep(Duration::from_millis(250));
    queue.roundtrip(&mut S).expect("roundtrip");

    let mut t = 1u32;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("daemon") {
        let fifo = args.get(1).expect("cần đường dẫn FIFO").clone();
        let ptr_mgr: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ()).expect("virtual pointer manager");
        let ptr = ptr_mgr.create_virtual_pointer(Some(&seat), &qh, ());
        // Toạ độ chuột tính trên vùng VIN_W × VIN_H (cỡ màn hình của sway).
        let extent = |var: &str, default: u32| std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
        let (ew, eh) = (extent("VIN_W", 1600), extent("VIN_H", 1000));
        queue.roundtrip(&mut S).expect("roundtrip");
        loop {
            // Mỗi lần một chương trình ghi vào FIFO rồi đóng, đọc được trọn các dòng nó ghi.
            let text = std::fs::read_to_string(&fifo).unwrap_or_default();
            for line in text.lines() {
                let w: Vec<&str> = line.split_whitespace().collect();
                // Mã nút chuột của Linux: BTN_LEFT, BTN_RIGHT, BTN_MIDDLE.
                let button = match w.get(1).copied() {
                    Some("right") => 0x111,
                    Some("middle") => 0x112,
                    _ => 0x110,
                };
                match w.first().copied() {
                    Some("move") if w.len() == 3 => {
                        let x: f64 = w[1].parse().unwrap_or(0.0);
                        let y: f64 = w[2].parse().unwrap_or(0.0);
                        ptr.motion_absolute(t, x as u32, y as u32, ew, eh);
                        ptr.frame();
                    }
                    Some("down") => {
                        ptr.button(t, button, ButtonState::Pressed);
                        ptr.frame();
                    }
                    Some("up") => {
                        ptr.button(t, button, ButtonState::Released);
                        ptr.frame();
                    }
                    Some("scroll") if w.len() == 2 => {
                        // N nấc bánh xe chuột, dương là cuộn xuống (như Wayland), mỗi nấc 15 đơn vị.
                        let n: i32 = w[1].parse().unwrap_or(0);
                        ptr.axis_source(AxisSource::Wheel);
                        ptr.axis_discrete(t, Axis::VerticalScroll, 15.0 * n as f64, n);
                        ptr.frame();
                    }
                    // Nhấn giữ / thả một phím (thử phím lặp khi giữ).
                    Some(dir @ ("keydown" | "keyup")) if w.len() == 2 => match code(w[1]) {
                        Some((c, _)) => kb.key(t, c, (dir == "keydown") as u32),
                        None => eprintln!("không biết phím {}", w[1]),
                    },
                    Some("key") => {
                        for chord in &w[1..] {
                            send_chord(&kb, chord, &mut t);
                        }
                    }
                    Some("quit") => return,
                    _ => eprintln!("lệnh lạ: {line}"),
                }
                t += 10;
                queue.roundtrip(&mut S).expect("roundtrip");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    for arg in args {
        let chords: Vec<String> = match arg.strip_prefix("type:") {
            Some(text) => text.chars().map(|c| c.to_string()).collect(),
            None => vec![arg.clone()],
        };
        for chord in chords {
            send_chord(&kb, &chord, &mut t);
            queue.roundtrip(&mut S).expect("roundtrip");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    queue.roundtrip(&mut S).expect("roundtrip");
}
