//! Menu ứng dụng: mở / đóng, gõ để tìm, mở app (nhờ compositor chạy).


use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};


use crate::model::apps;
use crate::services::apps as app_files;
use crate::ui::launcher::{self};

use super::*;

impl Bar {
    pub(super) fn toggle_launcher(&mut self) {
        if self.launcher.is_some() {
            self.close_launcher();
        } else {
            self.open_launcher();
        }
    }

    /// Chạy một lệnh (qua `sh -c`): nhờ compositor chạy, không có compositor thì tự chạy.
    pub(super) fn run_command(&mut self, command: String, app_ids: Vec<String>) {
        self.link.launch(command, false, app_ids);
    }

    /// Mở app ở vị trí `pos` của danh sách đang hiện: compositor chạy nó, menu đóng lại.
    pub(super) fn launch(&mut self, pos: usize) {
        let Some(&i) = self.menu.results.get(pos) else { return };
        let app = &self.apps[i];
        *self.app_counts.entry(app.id.clone()).or_insert(0) += 1;
        app_files::save_counts(&self.app_counts);
        let (command, terminal) = (platform::desktop_entry::strip_field_codes(&app.exec), app.terminal);
        let app_ids = apps::app_ids(app);
        self.close_launcher();
        self.link.launch(command, terminal, app_ids);
    }

    /// Phím khi menu ứng dụng đang mở: gõ để tìm, mũi tên chọn, Enter mở, Esc đóng.
    pub(super) fn launcher_key(&mut self, event: &KeyEvent) {
        let k = event.keysym;
        if k == Keysym::Escape {
            self.close_launcher();
            return;
        } else if k == Keysym::Return || k == Keysym::KP_Enter {
            let pos = self.menu.selected;
            self.launch(pos);
            return;
        } else if k == Keysym::Up {
            self.menu.move_by(-1);
        } else if k == Keysym::Down || k == Keysym::Tab {
            self.menu.move_by(1);
        } else if k == Keysym::Page_Up {
            self.menu.move_by(-(launcher::ROWS as i32));
        } else if k == Keysym::Page_Down {
            self.menu.move_by(launcher::ROWS as i32);
        } else if k == Keysym::BackSpace {
            if self.menu.query.pop().is_none() {
                return;
            }
            self.menu.refresh(&self.apps, &self.app_counts);
        } else if let Some(text) = event.utf8.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
            self.menu.query.push_str(text);
            self.menu.refresh(&self.apps, &self.app_counts);
        } else {
            return;
        }
        self.draw_launcher();
    }
}
