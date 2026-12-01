//! Chế độ thử (`LINUX_DISTRO_FAKE_SYSTEM=1`): trạng thái mẫu, các việc chỉ đổi trạng thái (không
//! đụng gì tới máy), để thử giao diện trong máy ảo không có Wi-Fi/Bluetooth.

use std::time::Duration;

use super::{SystemBackend, busy_text};
use crate::model::system::{self, Action, BtDevice, System};

pub struct Fake {
    sys: System,
}

impl Fake {
    pub fn new() -> Self {
        Self { sys: system::sample() }
    }

    fn apply(&mut self, a: &Action) -> Result<Option<String>, String> {
        let s = &mut self.sys;
        match a.clone() {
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
                        return Err("Wrong password, or the network needs one".into());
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
                return Ok(Some(format!("Test mode: skipped {a:?}")));
            }
        }
        Ok(None)
    }
}

impl SystemBackend for Fake {
    fn read(&mut self) -> System {
        self.sys.clone()
    }

    fn read_quick(&mut self, sys: &mut System) {
        sys.audio = self.sys.audio;
        sys.mic_muted = self.sys.mic_muted;
        sys.brightness = self.sys.brightness;
        sys.backlight_max = self.sys.backlight_max;
    }

    fn act(&mut self, action: &Action, sys: &System) -> Result<Option<String>, String> {
        // Việc thật mất vài giây (kết nối, ghép đôi): giả lập cho thấy dòng "đang làm".
        if busy_text(action, sys).is_some() {
            std::thread::sleep(Duration::from_millis(1200));
        }
        self.apply(action)
    }

    /// Không có gì tự đổi: chỉ đọc lại sau mỗi việc.
    fn poll_interval(&self) -> Option<Duration> {
        None
    }
}
