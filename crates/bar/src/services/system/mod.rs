//! Đọc và đổi trạng thái máy (Wi-Fi, Bluetooth, âm lượng, độ sáng, pin, nguồn) ở một luồng riêng:
//! thanh bar không bao giờ phải chờ một lệnh chạy lâu.
//!
//! [`SystemBackend`] là nơi đọc / làm thật: [`real::Real`] chạy công cụ của hệ thống, [`fake::Fake`]
//! (`LINUX_DISTRO_FAKE_SYSTEM=1`) giả lập để thử giao diện. [`drive`] là vòng lặp chung: nhận việc,
//! gộp việc trùng, báo "đang làm", làm, đọc lại, giữ câu báo lỗi một lúc.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

pub mod fake;
pub mod parse;
#[cfg(target_os = "linux")]
pub mod real;

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::model::system::{Action, System};

/// Câu báo kết quả (lỗi hay không) giữ lại chừng này dù trạng thái được đọc lại.
const MESSAGE_KEEP: Duration = Duration::from_secs(6);

/// Nơi đọc và đổi trạng thái máy.
pub trait SystemBackend: Send + 'static {
    /// Trạng thái máy lúc này (`busy`, `message` để trống: vòng lặp tự giữ).
    fn read(&mut self) -> System;
    /// Chỉ đọc lại âm lượng, micro, độ sáng (sau việc cần nhanh như kéo thanh trượt).
    fn read_quick(&mut self, sys: &mut System);
    /// Làm một việc. `Ok(Some(câu))`: xong, kèm câu báo không phải lỗi; `Err(câu)`: lỗi.
    fn act(&mut self, action: &Action, sys: &System) -> Result<Option<String>, String>;
    /// Bao lâu tự đọc lại một lần; `None`: chỉ đọc lại sau mỗi việc.
    fn poll_interval(&self) -> Option<Duration>;
}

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
#[cfg(target_os = "linux")]
pub fn spawn() -> (Backend, smithay_client_toolkit::reexports::calloop::channel::Channel<System>) {
    let fake = std::env::var_os("LINUX_DISTRO_FAKE_SYSTEM").is_some_and(|v| v != "0" && !v.is_empty());
    let (tx, rx) = mpsc::channel();
    let (out, channel) = smithay_client_toolkit::reexports::calloop::channel::channel();
    let send = move |sys| {
        let _ = out.send(sys);
    };
    std::thread::spawn(move || {
        if fake {
            drive(fake::Fake::new(), rx, send);
        } else {
            drive(real::Real::default(), rx, send);
        }
    });
    (Backend { tx }, channel)
}

/// Trạng thái vừa đọc `fresh`, giữ việc đang làm của `prev`, và câu báo nếu còn trong lúc giữ.
fn merge(fresh: System, prev: &System, message_at: Option<Instant>) -> System {
    let keep = message_at.is_some_and(|t| t.elapsed() < MESSAGE_KEEP);
    System { busy: prev.busy.clone(), message: if keep { prev.message.clone() } else { None }, ..fresh }
}

/// Vòng lặp của luồng chạy lệnh: làm từng việc nhận qua `actions`, gửi trạng thái mới qua `out`.
/// Dừng khi bên gửi việc đóng.
pub fn drive<B: SystemBackend>(mut backend: B, actions: mpsc::Receiver<Action>, mut out: impl FnMut(System)) {
    let mut message_at: Option<Instant> = None;
    let mut sys = merge(backend.read(), &System::default(), None);
    out(sys.clone());
    loop {
        let first = match backend.poll_interval() {
            Some(wait) => match actions.recv_timeout(wait) {
                Ok(a) => a,
                Err(RecvTimeoutError::Timeout) => {
                    let new = merge(backend.read(), &sys, message_at);
                    if new != sys {
                        sys = new;
                        out(sys.clone());
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match actions.recv() {
                Ok(a) => a,
                Err(_) => return,
            },
        };
        let mut batch = vec![first];
        batch.extend(actions.try_iter());
        for a in coalesce(batch) {
            if let Some(text) = busy_text(&a, &sys) {
                sys.busy = Some(text);
                out(sys.clone());
            }
            let result = backend.act(&a, &sys);
            sys.busy = None;
            sys.message = match result {
                Ok(None) => None,
                Ok(Some(text)) => Some((text, false)),
                Err(text) => Some((text, true)),
            };
            message_at = sys.message.as_ref().map(|_| Instant::now());
            // Âm lượng, độ sáng (thanh trượt, phím trên bàn phím) cần nhanh: chỉ đọc lại phần đó,
            // không chờ nmcli và bluetoothctl.
            if is_quick(&a) {
                backend.read_quick(&mut sys);
            } else {
                sys = merge(backend.read(), &sys, message_at);
            }
            out(sys.clone());
        }
    }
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

/// Việc chỉ đổi âm lượng hay độ sáng.
fn is_quick(a: &Action) -> bool {
    matches!(a, Action::SetVolume(_) | Action::ToggleMute | Action::SetMute(_) | Action::SetMicMute(_) | Action::SetBrightness(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::system::{self, Audio};

    /// Backend ghi lại việc đã làm; trả lỗi cho việc nào được bảo trước.
    struct Scripted {
        sys: System,
        done: std::sync::Arc<std::sync::Mutex<Vec<Action>>>,
        fail: Option<Action>,
    }

    impl SystemBackend for Scripted {
        fn read(&mut self) -> System {
            self.sys.clone()
        }

        fn read_quick(&mut self, sys: &mut System) {
            sys.audio = self.sys.audio;
        }

        fn act(&mut self, action: &Action, _: &System) -> Result<Option<String>, String> {
            self.done.lock().unwrap().push(action.clone());
            if let Action::SetVolume(v) = action {
                self.sys.audio = Some(Audio { volume: *v, muted: false });
            }
            if self.fail.as_ref() == Some(action) { Err("hỏng".into()) } else { Ok(None) }
        }

        fn poll_interval(&self) -> Option<Duration> {
            None
        }
    }

    fn run(backend: impl SystemBackend, actions: Vec<Action>) -> Vec<System> {
        let (tx, rx) = mpsc::channel();
        for a in actions {
            tx.send(a).unwrap();
        }
        drop(tx);
        let mut seen = Vec::new();
        drive(backend, rx, |s| seen.push(s));
        seen
    }

    #[test]
    fn slider_bursts_are_merged_and_errors_reported() {
        let done = std::sync::Arc::default();
        let backend = Scripted { sys: system::sample(), done: std::sync::Arc::clone(&done), fail: Some(Action::ScanWifi) };
        let seen = run(backend, vec![Action::SetVolume(0.2), Action::SetVolume(0.3), Action::SetVolume(0.4), Action::ScanWifi]);
        assert_eq!(*done.lock().unwrap(), [Action::SetVolume(0.4), Action::ScanWifi], "chỉ làm lần kéo cuối");
        assert_eq!(seen[1].audio.map(|a| a.volume), Some(0.4));
        // ScanWifi: báo "đang làm" trước, rồi lỗi.
        assert_eq!(seen[2].busy.as_deref(), Some("Scanning for networks…"));
        assert_eq!(seen[3].busy, None);
        assert_eq!(seen[3].message, Some(("hỏng".into(), true)));
    }

    #[test]
    fn fake_backend_asks_for_a_password() {
        let seen = run(fake::Fake::new(), vec![Action::ConnectWifi { ssid: "TP-Link_5G".into(), password: None }, Action::Reboot]);
        let wrong = seen.iter().find(|s| s.message.as_ref().is_some_and(|(_, err)| *err)).expect("báo sai mật khẩu");
        assert!(wrong.message.as_ref().unwrap().0.contains("password"));
        assert_eq!(seen.last().unwrap().message, Some(("Test mode: skipped Reboot".into(), false)));
    }
}
