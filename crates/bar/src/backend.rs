#![cfg(target_os = "linux")]
//! Đọc và đổi trạng thái máy bằng công cụ có sẵn trên CachyOS/Arch, ở một luồng riêng (thanh bar
//! không bao giờ phải chờ một lệnh chạy lâu):
//!
//! - Wi-Fi: `nmcli` (NetworkManager).
//! - Bluetooth: `bluetoothctl` (BlueZ).
//! - Âm lượng: `wpctl` (PipeWire/WirePlumber).
//! - Độ sáng: đọc `/sys/class/backlight`, đặt qua logind (`busctl`, không cần quyền root), không
//!   được thì `brightnessctl`.
//! - Pin: `/sys/class/power_supply`.
//! - Ngủ, khởi động lại, tắt máy: `systemctl` (logind cho phép người dùng đang ngồi trước máy).
//!
//! Thiếu công cụ nào thì phần đó là `None` và bảng điều khiển ghi "Không có". Chế độ thử
//! (`LINUX_DISTRO_FAKE_SYSTEM=1`) dùng trạng thái mẫu và giả lập các việc, để thử giao diện trong
//! máy ảo không có Wi-Fi/Bluetooth.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};

use crate::system::{self, Action, Battery, BtDevice, Bluetooth, System, Wifi};

/// Đầu gửi việc cho luồng chạy lệnh.
pub struct Backend {
    tx: mpsc::Sender<Action>,
}

impl Backend {
    pub fn send(&self, action: Action) {
        let _ = self.tx.send(action);
    }
}

/// Bật luồng chạy lệnh. Trạng thái mới gửi về vòng lặp chính qua kênh trả về.
pub fn spawn() -> (Backend, Channel<System>) {
    let fake = std::env::var_os("LINUX_DISTRO_FAKE_SYSTEM").is_some_and(|v| v != "0" && !v.is_empty());
    let (tx, rx) = mpsc::channel();
    let (out, channel) = channel::channel();
    std::thread::spawn(move || {
        if fake {
            Fake::new().run(rx, out);
        } else {
            Real::default().run(rx, out);
        }
    });
    (Backend { tx }, channel)
}

/// Gộp các việc đang chờ: kéo thanh trượt sinh ra rất nhiều SetVolume liên tiếp, chỉ cần cái cuối.
fn coalesce(actions: Vec<Action>) -> Vec<Action> {
    let mut out: Vec<Action> = Vec::new();
    for a in actions {
        let same = |b: &Action| {
            matches!((&a, b), (Action::SetVolume(_), Action::SetVolume(_)) | (Action::SetBrightness(_), Action::SetBrightness(_)))
        };
        if let Some(i) = out.iter().position(same) {
            out.remove(i);
        }
        out.push(a);
    }
    out
}

/// Câu báo đang làm, cho việc có thể mất vài giây.
fn busy_text(a: &Action, sys: &System) -> Option<String> {
    let bt_name = |mac: &str| {
        sys.bluetooth
            .as_ref()
            .and_then(|b| b.devices.iter().find(|d| d.mac == mac))
            .map_or(mac.to_string(), |d| d.name.clone())
    };
    Some(match a {
        Action::ConnectWifi { ssid, .. } => format!("Connecting to {ssid}…"),
        Action::ScanWifi => "Scanning for networks…".into(),
        Action::ConnectBt(mac) => format!("Connecting {}…", bt_name(mac)),
        Action::PairBt(mac) => format!("Pairing {}…", bt_name(mac)),
        Action::DisconnectBt(mac) => format!("Disconnecting {}…", bt_name(mac)),
        _ => return None,
    })
}

/// Chạy một lệnh, chờ tối đa `timeout`. Trả về (thành công, stdout, stderr); không chạy được thì `None`.
fn run(cmd: &str, args: &[&str], timeout: Duration) -> Option<(bool, String, String)> {
    let mut child = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                // Quá lâu (ví dụ bluetoothctl chờ mãi khi bluetoothd không chạy): bỏ.
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    }?;
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    Some((status.success(), out, err))
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    run(cmd, args, Duration::from_secs(3)).filter(|(ok, ..)| *ok).map(|(_, out, _)| out)
}

/// Chạy một việc; `Err` là câu báo lỗi cho người dùng.
fn exec(cmd: &str, args: &[&str], timeout: Duration) -> Result<(), String> {
    match run(cmd, args, timeout) {
        None => Err(format!("Could not run {cmd} (not installed, or it took too long)")),
        Some((true, ..)) => Ok(()),
        Some((false, out, err)) => {
            let text = if err.trim().is_empty() { out } else { err };
            Err(text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Failed").to_string())
        }
    }
}

#[derive(Default)]
struct Real {
    /// Loại thiết bị Bluetooth theo địa chỉ (đọc một lần bằng `bluetoothctl info`).
    bt_icons: HashMap<String, String>,
    bt_scan: Option<Child>,
    message_at: Option<Instant>,
}

impl Real {
    fn run(mut self, rx: mpsc::Receiver<Action>, out: channel::Sender<System>) {
        let mut sys = self.read(&System::default());
        let _ = out.send(sys.clone());
        loop {
            // Đang tìm thiết bị Bluetooth thì cập nhật thường hơn để thấy thiết bị mới hiện ra.
            let wait = if self.bt_scan.is_some() { Duration::from_millis(1500) } else { Duration::from_secs(4) };
            match rx.recv_timeout(wait) {
                Ok(first) => {
                    let mut actions = vec![first];
                    actions.extend(rx.try_iter());
                    for a in coalesce(actions) {
                        if let Some(text) = busy_text(&a, &sys) {
                            sys.busy = Some(text);
                            let _ = out.send(sys.clone());
                        }
                        let result = self.act(&a, &sys);
                        sys.busy = None;
                        sys.message = result.err().map(|e| (e, true));
                        self.message_at = sys.message.as_ref().map(|_| Instant::now());
                        // Âm lượng, độ sáng (thanh trượt, phím trên bàn phím) cần nhanh: chỉ đọc lại
                        // phần đó, không chờ nmcli và bluetoothctl.
                        if is_quick(&a) {
                            read_quick(&mut sys);
                        } else {
                            sys = self.read(&sys);
                        }
                        let _ = out.send(sys.clone());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let new = self.read(&sys);
                    if new != sys {
                        sys = new;
                        let _ = out.send(sys.clone());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Đọc lại toàn bộ trạng thái (giữ việc đang làm và câu báo của lần trước).
    fn read(&mut self, prev: &System) -> System {
        if let Some(child) = self.bt_scan.as_mut() {
            if !matches!(child.try_wait(), Ok(None)) {
                self.bt_scan = None;
            }
        }
        let keep_message = self.message_at.is_some_and(|t| t.elapsed() < Duration::from_secs(6));
        System {
            wifi: read_wifi(),
            bluetooth: self.read_bluetooth(),
            audio: read_audio(),
            mic_muted: read_mic_muted(),
            brightness: read_brightness(),
            backlight_max: backlight().map_or(0, |(_, _, max)| max),
            battery: read_battery(),
            busy: prev.busy.clone(),
            message: if keep_message { prev.message.clone() } else { None },
        }
    }

    fn read_bluetooth(&mut self) -> Option<Bluetooth> {
        let powered = system::parse_bt_powered(&output("bluetoothctl", &["show"])?)?;
        let mut devices = Vec::new();
        if powered {
            let all = system::parse_bt_devices(&output("bluetoothctl", &["devices"]).unwrap_or_default());
            let paired = system::parse_bt_devices(&output("bluetoothctl", &["devices", "Paired"]).unwrap_or_default());
            let connected = system::parse_bt_devices(&output("bluetoothctl", &["devices", "Connected"]).unwrap_or_default());
            for (mac, name) in all {
                let is_paired = paired.iter().any(|(m, _)| *m == mac);
                // Thiết bị lạ chưa có tên thật (tên chỉ là địa chỉ) thì bỏ qua cho đỡ rối.
                if !is_paired && name.replace('-', ":") == mac {
                    continue;
                }
                let icon = if is_paired {
                    self.bt_icons
                        .entry(mac.clone())
                        .or_insert_with(|| system::parse_bt_icon(&output("bluetoothctl", &["info", &mac]).unwrap_or_default()))
                        .clone()
                } else {
                    String::new()
                };
                devices.push(BtDevice {
                    connected: connected.iter().any(|(m, _)| *m == mac),
                    paired: is_paired,
                    mac,
                    name,
                    icon,
                });
            }
            devices.sort_by(|a, b| b.paired.cmp(&a.paired).then(b.connected.cmp(&a.connected)).then(a.name.cmp(&b.name)));
        }
        Some(Bluetooth { powered, scanning: self.bt_scan.is_some(), devices })
    }

    fn act(&mut self, a: &Action, sys: &System) -> Result<(), String> {
        let long = Duration::from_secs(45);
        let short = Duration::from_secs(10);
        match a {
            Action::SetWifi(on) => exec("nmcli", &["radio", "wifi", if *on { "on" } else { "off" }], short),
            Action::ScanWifi => {
                // Tìm quá dày thì NetworkManager từ chối; không sao, danh sách cũ vẫn dùng được.
                let _ = exec("nmcli", &["device", "wifi", "rescan"], short);
                std::thread::sleep(Duration::from_secs(2));
                Ok(())
            }
            Action::ConnectWifi { ssid, password } => {
                let saved = sys.wifi.as_ref().and_then(|w| w.networks.iter().find(|n| n.ssid == *ssid)).is_some_and(|n| n.saved);
                let result = match password {
                    // Mật khẩu đi qua tham số dòng lệnh của nmcli trong vài giây (cách nmcli hỗ trợ).
                    Some(pw) => exec("nmcli", &["device", "wifi", "connect", ssid, "password", pw], long),
                    None if saved => exec("nmcli", &["connection", "up", "id", ssid], long),
                    None => exec("nmcli", &["device", "wifi", "connect", ssid], long),
                };
                result.map_err(|e| {
                    if e.contains("Secrets were required") || e.contains("802-1X") || e.contains("(7)") {
                        "Wrong password, or the network needs one".to_string()
                    } else {
                        e
                    }
                })
            }
            Action::DisconnectWifi => match sys.wifi.as_ref().and_then(Wifi::active) {
                Some(n) => exec("nmcli", &["connection", "down", "id", &n.ssid], short),
                None => Ok(()),
            },
            Action::SetBluetooth(on) => exec("bluetoothctl", &["power", if *on { "on" } else { "off" }], short),
            Action::ScanBluetooth => {
                if self.bt_scan.is_none() {
                    self.bt_scan = Command::new("bluetoothctl")
                        .args(["--timeout", "15", "scan", "on"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .ok();
                }
                Ok(())
            }
            Action::ConnectBt(mac) => exec("bluetoothctl", &["connect", mac], long),
            Action::DisconnectBt(mac) => exec("bluetoothctl", &["disconnect", mac], short),
            Action::PairBt(mac) => {
                exec("bluetoothctl", &["pair", mac], long)?;
                exec("bluetoothctl", &["trust", mac], short)?;
                exec("bluetoothctl", &["connect", mac], long)
            }
            Action::SetVolume(v) => exec("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{:.2}", v.clamp(0.0, 1.0))], short),
            Action::ToggleMute => exec("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"], short),
            Action::SetMute(on) => exec("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", if *on { "1" } else { "0" }], short),
            Action::SetMicMute(on) => exec("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", if *on { "1" } else { "0" }], short),
            Action::SetBrightness(v) => set_brightness(*v),
            Action::Suspend => exec("systemctl", &["suspend"], short),
            Action::Reboot => exec("systemctl", &["reboot"], short),
            Action::PowerOff => exec("systemctl", &["poweroff"], short),
        }
    }
}

/// Việc chỉ đổi âm lượng hay độ sáng.
fn is_quick(a: &Action) -> bool {
    matches!(a, Action::SetVolume(_) | Action::ToggleMute | Action::SetMute(_) | Action::SetMicMute(_) | Action::SetBrightness(_))
}

/// Đọc lại riêng âm lượng, micro và độ sáng.
fn read_quick(sys: &mut System) {
    sys.audio = read_audio();
    sys.mic_muted = read_mic_muted();
    sys.brightness = read_brightness();
    sys.backlight_max = backlight().map_or(0, |(_, _, max)| max);
}

fn read_audio() -> Option<system::Audio> {
    output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).and_then(|t| system::parse_wpctl(&t))
}

fn read_mic_muted() -> Option<bool> {
    output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).and_then(|t| system::parse_wpctl(&t)).map(|a| a.muted)
}

fn read_brightness() -> Option<f32> {
    backlight().map(|(_, cur, max)| cur as f32 / max.max(1) as f32)
}

fn read_wifi() -> Option<Wifi> {
    // Không có card Wi-Fi (hoặc không có NetworkManager) thì không hiện gì.
    let devices = output("nmcli", &["-t", "-f", "TYPE", "device"])?;
    if !devices.lines().any(|l| l.trim() == "wifi") {
        return None;
    }
    let enabled = output("nmcli", &["-t", "-f", "WIFI", "general"])?.trim() == "enabled";
    let mut networks = Vec::new();
    if enabled {
        let saved = system::parse_nmcli_saved(&output("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"]).unwrap_or_default());
        let list = output("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"])
            .unwrap_or_default();
        networks = system::parse_nmcli_wifi(&list, &saved);
    }
    Some(Wifi { enabled, networks })
}

/// Màn hình có đèn nền điều chỉnh được: (tên, độ sáng hiện tại, độ sáng tối đa).
fn backlight() -> Option<(String, u64, u64)> {
    let dir = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path();
    let num = |f: &str| std::fs::read_to_string(dir.join(f)).ok()?.trim().parse::<u64>().ok();
    Some((dir.file_name()?.to_string_lossy().into_owned(), num("brightness")?, num("max_brightness")?))
}

fn set_brightness(v: f32) -> Result<(), String> {
    let Some((name, _, max)) = backlight() else { return Err("This screen's brightness can't be adjusted".into()) };
    // Ít nhất một mức thật, không bao giờ 0: có màn hình laptop tắt hẳn đèn nền ở mức 0 (như KDE
    // PowerDevil, backlightbrightness.cpp).
    let value = (v.clamp(0.0, 1.0) * max as f32).round().max(1.0) as u64;
    let logind = exec(
        "busctl",
        &[
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1/session/auto",
            "org.freedesktop.login1.Session",
            "SetBrightness",
            "ssu",
            "backlight",
            &name,
            &value.to_string(),
        ],
        Duration::from_secs(5),
    );
    logind.or_else(|_| exec("brightnessctl", &["set", &format!("{}%", (v * 100.0).round() as u32)], Duration::from_secs(5)))
}

fn read_battery() -> Option<Battery> {
    let dir: PathBuf = std::fs::read_dir("/sys/class/power_supply")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| std::fs::read_to_string(p.join("type")).is_ok_and(|t| t.trim() == "Battery"))?;
    let read = |f: &str| std::fs::read_to_string(Path::new(&dir).join(f)).ok().map(|s| s.trim().to_string());
    let percent = read("capacity")?.parse::<u8>().ok()?.min(100);
    let status = read("status").unwrap_or_default();
    Some(Battery { percent, charging: status == "Charging", full: status == "Full" })
}

/// Chế độ thử: trạng thái mẫu, các việc chỉ đổi trạng thái (không đụng gì tới máy).
struct Fake {
    sys: System,
}

impl Fake {
    fn new() -> Self {
        Self { sys: system::sample() }
    }

    fn run(mut self, rx: mpsc::Receiver<Action>, out: channel::Sender<System>) {
        let _ = out.send(self.sys.clone());
        for a in rx {
            if let Some(text) = busy_text(&a, &self.sys) {
                self.sys.busy = Some(text);
                self.sys.message = None;
                let _ = out.send(self.sys.clone());
                std::thread::sleep(Duration::from_millis(1200));
            }
            self.sys.busy = None;
            self.sys.message = None;
            self.act(a);
            let _ = out.send(self.sys.clone());
        }
    }

    fn act(&mut self, a: Action) {
        let s = &mut self.sys;
        match a {
            Action::SetWifi(on) => {
                if let Some(w) = s.wifi.as_mut() {
                    w.enabled = on;
                }
            }
            Action::ScanWifi => {}
            Action::ConnectWifi { ssid, password } => {
                if let Some(w) = s.wifi.as_mut() {
                    let needs = w.networks.iter().find(|n| n.ssid == ssid).is_some_and(|n| n.secure && !n.saved);
                    if needs && password.as_deref().is_none_or(|p| p.len() < 8 || p == "sai-mat-khau") {
                        s.message = Some(("Wrong password, or the network needs one".into(), true));
                        return;
                    }
                    for n in &mut w.networks {
                        n.active = n.ssid == ssid;
                        if n.active {
                            n.saved = true;
                        }
                    }
                    w.networks.sort_by(|a, b| b.active.cmp(&a.active).then(b.signal.cmp(&a.signal)));
                }
            }
            Action::DisconnectWifi => {
                if let Some(w) = s.wifi.as_mut() {
                    w.networks.iter_mut().for_each(|n| n.active = false);
                }
            }
            Action::SetBluetooth(on) => {
                if let Some(b) = s.bluetooth.as_mut() {
                    b.powered = on;
                }
            }
            Action::ScanBluetooth => {
                if let Some(b) = s.bluetooth.as_mut() {
                    if !b.devices.iter().any(|d| d.name == "Loa JBL Flip") {
                        b.devices.push(BtDevice {
                            mac: "AA:BB:CC:DD:EE:09".into(),
                            name: "Loa JBL Flip".into(),
                            icon: "audio-card".into(),
                            paired: false,
                            connected: false,
                        });
                    }
                }
            }
            Action::ConnectBt(mac) | Action::PairBt(mac) => {
                if let Some(d) = s.bluetooth.as_mut().and_then(|b| b.devices.iter_mut().find(|d| d.mac == mac)) {
                    d.paired = true;
                    d.connected = true;
                }
            }
            Action::DisconnectBt(mac) => {
                if let Some(d) = s.bluetooth.as_mut().and_then(|b| b.devices.iter_mut().find(|d| d.mac == mac)) {
                    d.connected = false;
                }
            }
            Action::SetVolume(v) => {
                if let Some(a) = s.audio.as_mut() {
                    a.volume = v.clamp(0.0, 1.0);
                }
            }
            Action::ToggleMute => {
                if let Some(a) = s.audio.as_mut() {
                    a.muted = !a.muted;
                }
            }
            Action::SetMute(on) => {
                if let Some(a) = s.audio.as_mut() {
                    a.muted = on;
                }
            }
            Action::SetMicMute(on) => {
                if s.mic_muted.is_some() {
                    s.mic_muted = Some(on);
                }
            }
            Action::SetBrightness(v) => s.brightness = Some(v.clamp(0.0, 1.0)),
            Action::Suspend | Action::Reboot | Action::PowerOff => {
                s.message = Some((format!("Test mode: skipped {a:?}"), false));
            }
        }
    }
}
