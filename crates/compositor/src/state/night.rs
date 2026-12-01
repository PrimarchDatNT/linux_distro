#![cfg(target_os = "linux")]
//! Night Light của phiên: giữ thiết lập, tính nhiệt độ màu theo lịch mỗi 30 giây, chuyển dần khi bật /
//! tắt, nhớ lần chọn gần nhất, báo trạng thái cho thanh bar. Luật tính ở `domain::night_light`; đặt
//! bảng gamma lên màn hình là việc của backend (`Backend::set_whitepoint`).

use std::time::{Duration, Instant};

use chrono::{Local, Offset, Timelike};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::domain::config::Config;
use crate::domain::night_light::{self as nl, Kde, Saved, Schedule, Settings};
use crate::state::Comp;

/// Tính lại theo lịch mỗi chừng này (lúc chuyển dần 30 phút, mỗi bước đổi chừng 30 K: không thấy).
const TICK: Duration = Duration::from_secs(30);
/// Bật / tắt thì chuyển dần trong chừng này.
const FADE: Duration = Duration::from_millis(1200);
const FADE_STEP: Duration = Duration::from_millis(40);
/// Kéo thanh trượt nhiệt độ: ghi file trạng thái sau khi thôi kéo chừng này.
const SAVE_AFTER: Duration = Duration::from_secs(2);

pub struct Night {
    pub settings: Settings,
    /// Màn hình đổi màu được (backend phần cứng, card có bảng gamma).
    pub available: bool,
    /// Nhiệt độ đang đặt lên màn hình.
    shown: f64,
    /// Đang chuyển dần: từ nhiệt độ này, bắt đầu lúc này.
    fade: Option<(f64, Instant)>,
    /// Đã hẹn ghi file trạng thái.
    save_at: Option<Instant>,
}

fn saved_path() -> Option<std::path::PathBuf> {
    platform::xdg::app_state_dir().map(|d| d.join("night-light"))
}

/// Toạ độ trong Night Light của KDE (cho `night-light = sun`), và các thiết lập khác của nó.
fn kde_settings() -> Kde {
    let text = platform::xdg::config_home().and_then(|c| std::fs::read_to_string(c.join("kwinrc")).ok()).unwrap_or_default();
    Kde::parse(&text)
}

impl Night {
    /// Đọc thiết lập: lần chọn gần nhất, lịch trong cấu hình, Night Light của KDE.
    pub fn load(config: &Config) -> Self {
        let kde = kde_settings();
        let saved = saved_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Saved::parse(&t)).unwrap_or_default();
        let configured = config.night_light.as_deref().and_then(|v| {
            let s = Schedule::parse(v, kde.location);
            if s.is_none() {
                eprintln!("Night Light: lịch '{v}' cần toạ độ trong Night Light của KDE, dùng lịch của KDE.");
            }
            s
        });
        let settings = nl::resolve(saved, configured, kde);
        eprintln!("Night Light: {settings:?}");
        Self { settings, available: false, shown: nl::NEUTRAL as f64, fade: None, save_at: None }
    }

    /// Nhiệt độ theo thiết lập và lịch lúc này.
    fn target(&self) -> f64 {
        let now = Local::now();
        let offset = now.offset().fix().local_minus_utc() / 60;
        let minute = now.hour() as f64 * 60.0 + now.minute() as f64 + now.second() as f64 / 60.0;
        nl::temperature_at(&self.settings, now.date_naive(), minute, offset)
    }

    /// Trạng thái cho thanh bar.
    pub fn info(&self) -> ipc::NightLight {
        let now = Local::now();
        let offset = now.offset().fix().local_minus_utc() / 60;
        let target = self.target();
        ipc::NightLight {
            available: self.available,
            enabled: self.settings.enabled,
            active: self.settings.enabled && target < nl::NEUTRAL as f64 - 0.5,
            temperature: self.settings.night,
            schedule: nl::schedule_text(self.settings.schedule, now.date_naive(), offset),
            sun: matches!(self.settings.schedule, Schedule::Sun { .. }),
        }
    }
}

impl Comp {
    /// Bắt đầu Night Light sau khi đã mở màn hình: đặt màu theo lịch ngay (không chuyển dần), hẹn
    /// tính lại mỗi 30 giây. Backend không đổi màu được (chạy lồng) thì chỉ báo là không có.
    pub fn night_start(&mut self) {
        self.night.available = self.backend.gamma_supported();
        if !self.night.available {
            eprintln!("Night Light: màn hình không đổi màu được (chạy lồng, hoặc card không có bảng gamma).");
            return;
        }
        let target = self.night.target();
        self.night_show(target);
        let timer = self.loop_handle.insert_source(Timer::from_duration(TICK), |_, _, data| {
            data.state.night_tick();
            TimeoutAction::ToDuration(TICK)
        });
        if timer.is_err() {
            eprintln!("Night Light: không hẹn được giờ tính lại theo lịch.");
        }
    }

    /// Tính lại theo lịch (đang chuyển dần thì để việc chuyển lo).
    fn night_tick(&mut self) {
        if self.night.fade.is_none() {
            let target = self.night.target();
            if (target - self.night.shown).abs() >= 1.0 {
                self.night_show(target);
            }
        }
        // Giờ bắt đầu / kết thúc ban đêm đổi theo ngày (lịch mặt trời), và "đang ngả vàng" đổi theo giờ.
        self.broadcast();
    }

    /// Đặt nhiệt độ lên màn hình.
    fn night_show(&mut self, kelvin: f64) {
        self.night.shown = kelvin;
        self.backend.set_whitepoint(nl::whitepoint(kelvin));
    }

    /// Lấy lại màu sau khi màn hình được dựng lại (cắm màn hình, quay lại từ TTY khác).
    pub fn night_reapply(&mut self) {
        self.backend.set_whitepoint(nl::whitepoint(self.night.shown));
    }

    /// Bật / tắt (từ trung tâm điều khiển): chuyển dần sang màu mới, nhớ lựa chọn.
    pub fn night_set_enabled(&mut self, on: bool) {
        if self.night.settings.enabled == on {
            return;
        }
        self.night.settings.enabled = on;
        self.night_save();
        self.night_fade();
        self.broadcast();
    }

    /// Đổi nhiệt độ ban đêm (kéo thanh trượt): đổi ngay, ghi file khi thôi kéo.
    pub fn night_set_temperature(&mut self, kelvin: u32) {
        let kelvin = kelvin.clamp(nl::MIN_TEMP, nl::NEUTRAL);
        if self.night.settings.night == kelvin {
            return;
        }
        self.night.settings.night = kelvin;
        if self.night.available && self.night.fade.is_none() {
            let target = self.night.target();
            self.night_show(target);
        }
        // Mỗi lần kéo dời hẹn ghi về sau; chỉ một hẹn giờ cho cả lượt kéo.
        let waiting = self.night.save_at.replace(Instant::now() + SAVE_AFTER).is_some();
        if !waiting {
            let save = self.loop_handle.insert_source(Timer::from_duration(SAVE_AFTER), |_, _, data| match data.state.night.save_at {
                Some(at) if Instant::now() < at => TimeoutAction::ToInstant(at),
                Some(_) => {
                    data.state.night_save();
                    TimeoutAction::Drop
                }
                None => TimeoutAction::Drop,
            });
            if save.is_err() {
                self.night_save();
            }
        }
        self.broadcast();
    }

    fn night_save(&mut self) {
        self.night.save_at = None;
        let Some(path) = saved_path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, Saved::format(&self.night.settings)) {
            eprintln!("Night Light: không ghi được {}: {e}", path.display());
        }
    }

    /// Chuyển dần từ màu đang hiện sang màu theo thiết lập mới.
    fn night_fade(&mut self) {
        if !self.night.available {
            return;
        }
        let running = self.night.fade.is_some();
        self.night.fade = Some((self.night.shown, Instant::now()));
        if running {
            return;
        }
        let timer = self.loop_handle.insert_source(Timer::from_duration(FADE_STEP), |_, _, data| {
            let night = &mut data.state.night;
            let Some((from, start)) = night.fade else { return TimeoutAction::Drop };
            let t = (start.elapsed().as_secs_f64() / FADE.as_secs_f64()).min(1.0);
            // Chậm dần ở cuối (ease-out).
            let eased = 1.0 - (1.0 - t).powi(2);
            let target = night.target();
            let kelvin = from + (target - from) * eased;
            if t >= 1.0 {
                night.fade = None;
            }
            let done = night.fade.is_none();
            data.state.night_show(kelvin);
            if done { TimeoutAction::Drop } else { TimeoutAction::ToDuration(FADE_STEP) }
        });
        if timer.is_err() {
            self.night.fade = None;
            let target = self.night.target();
            self.night_show(target);
        }
    }
}
