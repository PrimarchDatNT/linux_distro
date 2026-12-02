#![cfg(target_os = "linux")]
//! Đổi chế độ hiển thị, tỉ lệ của màn hình lúc đang chạy (`tre --output`, như System Settings →
//! Display của KDE), và nhớ cho từng màn hình (`domain::displays`).
//!
//! Đổi chế độ thì có thể màn hình (TV) không hiện được: phải xác nhận trong [`CONFIRM_SECS`] giây
//! ([`Comp::confirm_output`]), không thì tự quay về chế độ, tỉ lệ cũ. Chỉ đổi tỉ lệ thì nhớ ngay.
//!
//! Method của `Comp` ở đây: `outputs_info`, `configure_output`, `confirm_output`, `revert_output_now`.

use std::time::Duration;

use ipc::{ConfigureResult, OutputInfo, OutputMode};
use smithay::output::{Mode, Output};
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::domain::config::{ModeChoice, guess_scale, normalize_scale};
use crate::domain::displays::{self, Identity, Known, SavedMode};
use crate::state::Comp;

/// Thời gian chờ xác nhận chế độ mới.
pub const CONFIRM_SECS: u32 = 15;

/// Thay đổi sẽ ghi nhớ: `None` là giữ nguyên điều đã nhớ, `Some(None)` là bỏ (về tự chọn).
#[derive(Clone, Copy, Debug, Default)]
struct Update {
    mode: Option<Option<SavedMode>>,
    scale: Option<Option<f64>>,
}

/// Chế độ vừa đổi, đang chờ xác nhận.
pub struct PendingChange {
    output: String,
    /// Chế độ và tỉ lệ trước khi đổi, để quay lại.
    old_mode: Mode,
    old_scale: f64,
    update: Update,
    timer: RegistrationToken,
}

fn hz(mode: &Mode) -> String {
    format!("{}×{} @ {:.2} Hz", mode.size.w, mode.size.h, mode.refresh as f64 / 1000.0)
}

fn identity(output: &Output) -> Identity {
    output.user_data().get::<Identity>().cloned().unwrap_or_default()
}

fn fail(message: impl Into<String>) -> ConfigureResult {
    ConfigureResult { ok: false, message: message.into(), confirm_secs: None }
}

impl Comp {
    /// Màn hình tên `name`; không ghi tên thì màn hình duy nhất đang cắm.
    fn find_output(&self, name: Option<&str>) -> Result<Output, String> {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let names = || outputs.iter().map(|o| o.name()).collect::<Vec<_>>().join(", ");
        match name {
            Some(n) => outputs.iter().find(|o| o.name() == n).cloned().ok_or_else(|| format!("không có màn hình {n} (đang có: {})", names())),
            None if outputs.len() == 1 => Ok(outputs[0].clone()),
            None => Err(format!("đang cắm {} màn hình, ghi tên màn hình muốn đổi: {}", outputs.len(), names())),
        }
    }

    /// Danh sách màn hình cho `tre --output`.
    pub fn outputs_info(&self) -> Vec<OutputInfo> {
        let saved = displays::load_saved();
        self.space
            .outputs()
            .map(|o| {
                let current = o.current_mode().unwrap_or(Mode { size: (0, 0).into(), refresh: 0 });
                let id = identity(o);
                let modes = self
                    .backend
                    .output_modes(o)
                    .into_iter()
                    .map(|m| OutputMode {
                        width: m.width as i32,
                        height: m.height as i32,
                        refresh_mhz: m.refresh,
                        preferred: m.preferred,
                        current: (m.width as i32, m.height as i32, m.refresh) == (current.size.w, current.size.h, current.refresh),
                    })
                    .collect();
                let physical = o.physical_properties().size;
                OutputInfo {
                    name: o.name(),
                    label: id.label.clone(),
                    width: current.size.w,
                    height: current.size.h,
                    refresh_mhz: current.refresh,
                    scale: o.current_scale().fractional_scale(),
                    physical_mm: (physical.w, physical.h),
                    modes,
                    remembered: id.identifier.is_some_and(|i| saved.iter().any(|s| s.identifier == i)),
                }
            })
            .collect()
    }

    /// `tre --output [tên] [--mode …] [--scale …]`: đổi ngay. Đổi chế độ thì chờ xác nhận (tự quay
    /// lại nếu không), chỉ đổi tỉ lệ thì nhớ luôn.
    pub fn configure_output(&mut self, name: Option<&str>, mode: Option<&str>, scale: Option<&str>) -> ConfigureResult {
        if self.lock.active() {
            return fail("màn hình đang khoá");
        }
        let output = match self.find_output(name) {
            Ok(o) => o,
            Err(e) => return fail(e),
        };
        let choice = match mode.map(|m| ModeChoice::parse(m.trim()).ok_or(m)).transpose() {
            Ok(c) => c,
            Err(m) => return fail(format!("không hiểu chế độ \"{m}\" (ví dụ: auto, 3840x2160, 3840x2160@30)")),
        };
        let scale = match scale.map(|s| displays::parse_scale(s).ok_or(s)).transpose() {
            Ok(s) => s,
            Err(s) => return fail(format!("không hiểu tỉ lệ \"{s}\" (ví dụ: auto, 1.5, 2, 150%)")),
        };
        if choice.is_none() && scale.is_none() {
            return fail("cần --mode và/hoặc --scale");
        }
        // Đang chờ xác nhận đổi chế độ ở màn hình khác: quay màn hình đó lại trước.
        if self.output_change.as_ref().is_some_and(|p| p.output != output.name()) {
            self.revert_output(true);
        }
        let old_mode = output.current_mode();
        let old_scale = output.current_scale().fractional_scale();
        let id = identity(&output);
        let mut update = Update::default();

        if let Some(choice) = choice {
            let modes = self.backend.output_modes(&output);
            if modes.is_empty() {
                return fail(self.backend.set_mode(&output, 0).err().unwrap_or_default());
            }
            // `auto`: như lúc cắm vào mà chưa nhớ gì (cấu hình, KDE, TV không cắt mép, tự chọn).
            let (choice, remember) = match choice {
                ModeChoice::Auto => {
                    let fresh = Known { saved: None, ..id.known.clone() };
                    (displays::initial_mode(&modes, self.config.configured_mode(&output.name()), &fresh).0, false)
                }
                c => (c, true),
            };
            let index = match displays::find_mode(&modes, choice) {
                Ok(i) => i,
                Err(e) => return fail(format!("{}: {e}", output.name())),
            };
            let new = match self.backend.set_mode(&output, index) {
                Ok(m) => m,
                Err(e) => return fail(format!("{}: {e}", output.name())),
            };
            update.mode = Some(remember.then_some((new.size.w as u16, new.size.h as u16, new.refresh)));
        }
        if let Some(scale) = scale {
            let value = scale.unwrap_or_else(|| {
                // `auto`: tỉ lệ KDE đã lưu, không có thì đoán theo cỡ và độ phân giải (mới).
                let size = output.current_mode().map_or((0, 0), |m| (m.size.w, m.size.h));
                let physical = output.physical_properties().size;
                id.known.kde_scale.unwrap_or_else(|| guess_scale((physical.w, physical.h), size))
            });
            let value = normalize_scale(value);
            // Mod+Ctrl+0 quay về tỉ lệ này (trừ khi file cấu hình ghi tỉ lệ khác).
            self.auto_scale.insert(output.name(), value);
            self.set_output_scale(&output, self.preferred_scale(&output));
            update.scale = Some(scale.map(|_| value));
        }
        self.outputs_changed();

        let now = output.current_mode();
        let summary = format!(
            "{}{}: {}, tỉ lệ {}",
            output.name(),
            if id.label.is_empty() { String::new() } else { format!(" ({})", id.label) },
            now.as_ref().map_or_else(|| "?".into(), hz),
            output.current_scale().fractional_scale()
        );
        eprintln!("Đổi màn hình theo yêu cầu: {summary}");
        let mode_changed = choice.is_some() && now != old_mode;
        if mode_changed || self.output_change.is_some() {
            // Chờ xác nhận. Đổi tiếp khi đang chờ thì vẫn quay về chế độ trước lần đổi đầu tiên.
            let (old_mode, old_scale, update) = match self.output_change.take() {
                Some(p) => {
                    self.loop_handle.remove(p.timer);
                    (p.old_mode, p.old_scale, Update { mode: update.mode.or(p.update.mode), scale: update.scale.or(p.update.scale) })
                }
                None => (old_mode.unwrap_or(Mode { size: (0, 0).into(), refresh: 0 }), old_scale, update),
            };
            let timer = self.loop_handle.insert_source(Timer::from_duration(Duration::from_secs(CONFIRM_SECS as u64)), |_, _, data| {
                // Lần hẹn giờ này tự bỏ sau khi chạy (Drop), không gỡ nó lần nữa.
                data.state.revert_output(false);
                TimeoutAction::Drop
            });
            let Ok(timer) = timer else {
                // Không hẹn được giờ quay lại: giữ luôn cho an toàn hơn là để màn hình đổi mà không ai biết.
                return ConfigureResult { ok: true, message: format!("{summary} (đã giữ)"), confirm_secs: None };
            };
            self.output_change = Some(PendingChange { output: output.name(), old_mode, old_scale, update, timer });
            return ConfigureResult {
                ok: true,
                message: format!("{summary}. Giữ trong {CONFIRM_SECS} giây, không thì tự quay lại."),
                confirm_secs: Some(CONFIRM_SECS),
            };
        }
        ConfigureResult { ok: true, message: format!("{summary}{}", self.remember_output(&output, update)), confirm_secs: None }
    }

    /// Giữ chế độ vừa đổi và nhớ cho màn hình đó.
    pub fn confirm_output(&mut self) -> ConfigureResult {
        let Some(p) = self.output_change.take() else { return fail("không có thay đổi nào đang chờ giữ") };
        self.loop_handle.remove(p.timer);
        let Some(output) = self.space.outputs().find(|o| o.name() == p.output).cloned() else {
            return fail(format!("màn hình {} đã rút", p.output));
        };
        let current = output.current_mode();
        let mode = current.as_ref().map_or_else(|| "?".into(), hz);
        // Vài TV kết nối lại sau khi đổi chế độ: màn hình được dựng lại theo chế độ cũ, đừng nhớ
        // chế độ không còn dùng.
        if let Some(Some((w, h, r))) = p.update.mode
            && current.is_none_or(|m| (m.size.w, m.size.h, m.refresh) != (w as i32, h as i32, r))
        {
            return fail(format!("màn hình {} vừa kết nối lại và đang ở {mode}: chạy lại lệnh đổi chế độ", p.output));
        }
        eprintln!("Giữ chế độ mới của màn hình {}: {mode}", p.output);
        ConfigureResult { ok: true, message: format!("Đã giữ {mode} cho {}{}", p.output, self.remember_output(&output, p.update)), confirm_secs: None }
    }

    /// Nút Revert: quay lại ngay chế độ, tỉ lệ trước khi đổi.
    pub fn revert_output_now(&mut self) -> ConfigureResult {
        let Some(name) = self.output_change.as_ref().map(|p| p.output.clone()) else { return fail("không có thay đổi nào đang chờ giữ") };
        self.revert_output(true);
        let now = self.space.outputs().find(|o| o.name() == name).and_then(|o| o.current_mode());
        ConfigureResult { ok: true, message: format!("{name} quay lại {}", now.as_ref().map_or_else(|| "?".into(), hz)), confirm_secs: None }
    }

    /// Hết giờ mà chưa xác nhận (hoặc sắp đổi màn hình khác): quay về chế độ, tỉ lệ cũ. `cancel_timer`:
    /// gỡ lần hẹn giờ quay lại (khi không phải chính nó gọi).
    fn revert_output(&mut self, cancel_timer: bool) {
        let Some(p) = self.output_change.take() else { return };
        if cancel_timer {
            self.loop_handle.remove(p.timer);
        }
        let Some(output) = self.space.outputs().find(|o| o.name() == p.output).cloned() else { return };
        let target = (p.old_mode.size.w, p.old_mode.size.h, p.old_mode.refresh);
        let index = self.backend.output_modes(&output).iter().position(|m| (m.width as i32, m.height as i32, m.refresh) == target);
        if let Some(Err(e)) = index.map(|i| self.backend.set_mode(&output, i)) {
            eprintln!("Không quay lại được chế độ cũ của màn hình {}: {e}", p.output);
        }
        self.auto_scale.insert(output.name(), p.old_scale);
        self.set_output_scale(&output, p.old_scale);
        self.outputs_changed();
        eprintln!("Không xác nhận trong {CONFIRM_SECS} giây: màn hình {} quay lại {}, tỉ lệ {}", p.output, hz(&p.old_mode), p.old_scale);
    }

    /// Ghi nhớ thiết lập của `output` (theo EDID). Trả về lời báo thêm cho người dùng.
    fn remember_output(&mut self, output: &Output, update: Update) -> String {
        let id = identity(output);
        let Some(identifier) = id.identifier else { return " (màn hình không báo EDID: không nhớ được cho lần sau)".into() };
        let mut saved = displays::load_saved();
        let old = saved.iter().find(|s| s.identifier == identifier).cloned();
        let mode = update.mode.unwrap_or_else(|| old.as_ref().and_then(|s| s.mode));
        let scale = update.scale.unwrap_or_else(|| old.as_ref().and_then(|s| s.scale));
        displays::remember(&mut saved, &identifier, &id.label, mode, scale);
        match displays::store_saved(&saved) {
            Ok(()) if mode.is_none() && scale.is_none() => ", đã bỏ thiết lập riêng (lần sau tự chọn)".into(),
            Ok(()) => format!(", đã nhớ cho màn hình {}", if id.label.is_empty() { &identifier } else { &id.label }),
            Err(e) => format!(" (không ghi được {}: {e})", displays::saved_path().map_or_else(String::new, |p| p.display().to_string())),
        }
    }
}
