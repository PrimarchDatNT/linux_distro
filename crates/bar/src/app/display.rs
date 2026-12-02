//! Trang Display của trung tâm điều khiển: hỏi compositor danh sách màn hình, gửi lệnh đổi tỉ lệ / chế
//! độ (`ipc::Command::ConfigureOutput`), đếm ngược hộp "Keep / Revert" (compositor tự quay lại khi
//! hết giờ, bar chỉ hiện giờ còn lại).

use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::model::display;
use crate::ui::panel::{Page, PanelHit};

use super::Bar;

impl Bar {
    /// Hỏi lại danh sách màn hình (trả lời tới qua `outputs_received`).
    pub(super) fn request_outputs(&mut self) {
        self.link.send(ipc::Command::Outputs);
    }

    pub(super) fn open_display_page(&mut self) {
        self.ui.page = Page::Display;
        self.ui.display_error = None;
        self.request_outputs();
    }

    /// Compositor báo danh sách màn hình.
    pub(super) fn outputs_received(&mut self, outputs: Vec<ipc::OutputInfo>) {
        self.outputs = outputs;
        self.draw_panel();
    }

    /// Compositor trả lời lệnh đổi / giữ / quay lại.
    pub(super) fn configure_received(&mut self, result: ipc::ConfigureResult) {
        self.ui.display_error = (!result.ok).then_some(result.message);
        match result.confirm_secs.filter(|_| result.ok) {
            Some(secs) => {
                self.display_deadline = Some(Instant::now() + Duration::from_secs(secs as u64));
                self.ui.display_confirm = Some(secs);
                self.start_display_countdown();
            }
            None if result.ok => {
                self.display_deadline = None;
                self.ui.display_confirm = None;
            }
            None => {}
        }
        self.request_outputs();
        self.draw_panel();
    }

    /// Mỗi giây cập nhật số giây còn lại; hết giờ thì compositor đã quay lại: hỏi lại màn hình.
    fn start_display_countdown(&mut self) {
        if self.display_ticking {
            return;
        }
        self.display_ticking = true;
        let res = self.loop_handle.insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, bar| {
            let Some(deadline) = bar.display_deadline else {
                bar.display_ticking = false;
                return TimeoutAction::Drop;
            };
            let left = deadline.saturating_duration_since(Instant::now()).as_secs_f64().round() as u32;
            if left == 0 {
                bar.display_deadline = None;
                bar.ui.display_confirm = None;
                bar.display_ticking = false;
                // Chờ compositor quay lại xong rồi mới hỏi.
                let _ = bar.loop_handle.insert_source(Timer::from_duration(Duration::from_millis(600)), |_, _, bar| {
                    bar.request_outputs();
                    TimeoutAction::Drop
                });
                bar.draw_panel();
                return TimeoutAction::Drop;
            }
            bar.ui.display_confirm = Some(left);
            bar.draw_panel();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        });
        if res.is_err() {
            self.display_ticking = false;
        }
    }

    /// Bấm trên trang Display (và ô Display ở trang chính).
    pub(super) fn display_click(&mut self, hit: PanelHit) {
        let configure = |name: &str, mode: Option<String>, scale: Option<String>| ipc::Command::ConfigureOutput { name: Some(name.to_string()), mode, scale };
        let cmd = match hit {
            PanelHit::DisplayOpen => {
                self.open_display_page();
                return;
            }
            PanelHit::DisplayKeep => ipc::Command::ConfirmOutput,
            PanelHit::DisplayRevert => ipc::Command::RevertOutput,
            PanelHit::DisplayScale(i, up) => {
                let Some(o) = self.outputs.get_mut(i) else { return };
                let next = display::step_scale(o.scale, up);
                // Hiện ngay tỉ lệ mới; compositor báo lại giá trị thật.
                o.scale = next;
                configure(&o.name, None, Some(format!("{next}")))
            }
            PanelHit::DisplayRate(i, mhz) => {
                let Some(o) = self.outputs.get(i) else { return };
                configure(&o.name, Some(display::mode_arg(o.width, o.height, Some(mhz))), None)
            }
            PanelHit::DisplayResolution(i, w, h) => {
                let Some(o) = self.outputs.get(i) else { return };
                configure(&o.name, Some(display::mode_arg(w, h, None)), None)
            }
            _ => return,
        };
        self.link.send(cmd);
    }
}
