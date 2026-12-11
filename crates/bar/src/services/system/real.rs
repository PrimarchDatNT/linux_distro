//! Máy thật: công cụ có sẵn trên CachyOS/Arch.
//!
//! - Wi-Fi: `nmcli` (NetworkManager).
//! - Bluetooth: `bluetoothctl` (BlueZ).
//! - Âm lượng: `wpctl` (PipeWire/WirePlumber).
//! - Độ sáng: đọc `/sys/class/backlight`, đặt qua logind (`busctl`, không cần quyền root), không
//!   được thì `brightnessctl`.
//! - Pin: `/sys/class/power_supply`.
//! - Ngủ, khởi động lại, tắt máy: `systemctl` (logind cho phép người dùng đang ngồi trước máy).
//!
//! Thiếu công cụ nào thì phần đó là `None` và bảng điều khiển ghi "Không có".

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{SystemBackend, parse};
use crate::model::system::{Action, Audio, Battery, BtDevice, Bluetooth, System, Wifi};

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
pub struct Real {
    /// Loại thiết bị Bluetooth theo địa chỉ (đọc một lần bằng `bluetoothctl info`).
    bt_icons: HashMap<String, String>,
    bt_scan: Option<Child>,
}

impl SystemBackend for Real {
    fn read(&mut self) -> System {
        if let Some(child) = self.bt_scan.as_mut() {
            if !matches!(child.try_wait(), Ok(None)) {
                self.bt_scan = None;
            }
        }
        let net = parse::parse_nmcli_devices(&output("nmcli", &["-t", "-f", "TYPE,STATE", "device"]).unwrap_or_default());
        System {
            // Không có card Wi-Fi (hoặc không có NetworkManager) thì không hiện gì.
            wifi: if net.wifi { read_wifi() } else { None },
            wired: net.wired,
            bluetooth: self.read_bluetooth(),
            audio: read_audio(),
            mic_muted: read_mic_muted(),
            brightness: read_brightness(),
            backlight_max: backlight().map_or(0, |(_, _, max)| max),
            battery: read_battery(),
            busy: None,
            message: None,
        }
    }

    fn read_quick(&mut self, sys: &mut System) {
        read_quick_into(sys);
    }

    fn act(&mut self, action: &Action, sys: &System) -> Result<Option<String>, String> {
        self.run_action(action, sys).map(|()| None)
    }

    /// Đang tìm thiết bị Bluetooth thì cập nhật thường hơn để thấy thiết bị mới hiện ra.
    fn poll_interval(&self) -> Option<Duration> {
        Some(if self.bt_scan.is_some() { Duration::from_millis(1500) } else { Duration::from_secs(4) })
    }
}

impl Real {
    fn read_bluetooth(&mut self) -> Option<Bluetooth> {
        let powered = parse::parse_bt_powered(&output("bluetoothctl", &["show"])?)?;
        let mut devices = Vec::new();
        if powered {
            let all = parse::parse_bt_devices(&output("bluetoothctl", &["devices"]).unwrap_or_default());
            let paired = parse::parse_bt_devices(&output("bluetoothctl", &["devices", "Paired"]).unwrap_or_default());
            let connected = parse::parse_bt_devices(&output("bluetoothctl", &["devices", "Connected"]).unwrap_or_default());
            for (mac, name) in all {
                let is_paired = paired.iter().any(|(m, _)| *m == mac);
                // Thiết bị lạ chưa có tên thật (tên chỉ là địa chỉ) thì bỏ qua cho đỡ rối.
                if !is_paired && name.replace('-', ":") == mac {
                    continue;
                }
                let icon = if is_paired {
                    self.bt_icons
                        .entry(mac.clone())
                        .or_insert_with(|| parse::parse_bt_icon(&output("bluetoothctl", &["info", &mac]).unwrap_or_default()))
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

    fn run_action(&mut self, a: &Action, sys: &System) -> Result<(), String> {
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

/// Đọc lại riêng âm lượng, micro và độ sáng.
fn read_quick_into(sys: &mut System) {
    sys.audio = read_audio();
    sys.mic_muted = read_mic_muted();
    sys.brightness = read_brightness();
    sys.backlight_max = backlight().map_or(0, |(_, _, max)| max);
}

fn read_audio() -> Option<Audio> {
    output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).and_then(|t| parse::parse_wpctl(&t))
}

fn read_mic_muted() -> Option<bool> {
    output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).and_then(|t| parse::parse_wpctl(&t)).map(|a| a.muted)
}

fn read_brightness() -> Option<f32> {
    backlight().map(|(_, cur, max)| cur as f32 / max.max(1) as f32)
}

fn read_wifi() -> Option<Wifi> {
    let enabled = output("nmcli", &["-t", "-f", "WIFI", "general"])?.trim() == "enabled";
    let mut networks = Vec::new();
    if enabled {
        let saved = parse::parse_nmcli_saved(&output("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"]).unwrap_or_default());
        let list = output("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"])
            .unwrap_or_default();
        networks = parse::parse_nmcli_wifi(&list, &saved);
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

