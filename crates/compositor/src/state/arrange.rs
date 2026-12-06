#![cfg(target_os = "linux")]
//! Xếp cửa sổ lên màn hình: tính bố cục của desktop đang xem, báo cỡ cho app, chọn cửa sổ giữ bàn
//! phím, báo trạng thái cho thanh bar. Cửa sổ tự do ở Desktop 3 theo cỡ app tự chọn.

use std::collections::HashSet;

use layout::WinId;
use smithay::desktop::{Window, layer_map_for_output};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER};
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer};
use smithay::input::keyboard::KeyboardHandle;
use smithay::wayland::input_method::InputMethodKeyboardGrab;

use crate::state::Comp;
use crate::state::desks::{Desk, float_area};

/// Một khe kéo được: giữa ô `index` và `index + 1` của nhóm `split`.

/// Bàn phím đang bị giữ bởi thứ khác bộ gõ (menu của app…). Bộ gõ (fcitx5) giữ bàn phím suốt lúc
/// một ô nhập liệu đang bật, việc đó không được chặn đổi focus hay mở menu.
pub fn grabbed_except_ime(keyboard: &KeyboardHandle<Comp>) -> bool {
    keyboard.is_grabbed() && !keyboard.with_grab(|_, g| g.is::<InputMethodKeyboardGrab>()).unwrap_or(false)
}

impl Comp {
    /// Đặt mọi cửa sổ theo mô hình hai desktop: hiện cửa sổ cần hiện ở đúng chỗ, báo kích thước
    /// cho app, ẩn phần còn lại, chuyển bàn phím sang cửa sổ đang chọn, rồi báo cho thanh bar.
    pub fn arrange(&mut self) {
        self.queue_redraw();
        // Khe giữa các ô theo cỡ màn hình (hoặc cấu hình): đặt trước khi tính bố cục.
        self.desks.tree.params.gap = crate::domain::config::gap_for(self.output_rect().size.w, self.config.gaps) as f32;
        let usable = self.usable_rect();
        let visible = self.desks.visible(usable, self.output_rect());
        let shown: HashSet<WinId> = visible.iter().map(|(id, _)| *id).collect();
        let hidden: Vec<Window> =
            self.desks.windows().filter(|(id, _)| !shown.contains(id)).map(|(_, w)| w.clone()).collect();
        for w in hidden {
            self.space.unmap_elem(&w);
            // Cửa sổ bị che (tab khác, desktop khác) không còn là cửa sổ đang chọn: báo cho app. Thiếu
            // bước này thì lúc hiện lại trạng thái "đang chọn" coi như không đổi, không có configure
            // nào; Chromium, Electron đã tự thu nhỏ (nút thu nhỏ) sẽ đứng hình mãi.
            if w.set_activated(false) {
                if let Some(tl) = w.toplevel().filter(|t| t.is_initial_configure_sent()) {
                    tl.send_pending_configure();
                }
            }
        }

        let focused = self.desks.focused();
        // Bấm chọn cửa sổ, chuyển tab, đổi desktop…: cửa sổ đang chọn thành cửa sổ dùng gần nhất.
        self.desks.note_focus();
        // Đặt theo thứ tự trả về (Desktop 3: dưới cùng trước), mỗi lần đặt là đưa lên trên cùng.
        for (id, rect) in visible {
            let Some(w) = self.desks.window(id).cloned() else { continue };
            w.set_activated(Some(id) == focused);
            // Cửa sổ tự do có thanh tiêu đề của compositor: `rect` là cả khung, app chỉ nhận phần dưới.
            let top = self.deco_top(id);
            let rect = Rectangle::new((rect.loc.x, rect.loc.y + top).into(), (rect.size.w, (rect.size.h - top).max(1)).into());
            let floating = self.desks.is_floating(id);
            let snap = if floating { self.desks.float_of(id).and_then(|f| f.snap(id)) } else { None };
            let fullscreen = self.desks.is_fullscreen(id);
            // Ô phóng to tạm ở Desktop 2 báo app là đang phóng to: nút phóng to của app đổi thành
            // nút thu lại, bấm vào thì về các ô như cũ.
            let zoomed = self.desks.zoomed() == Some(id);
            let maximized = !fullscreen && (zoomed || snap == Some(layout::Snap::Maximized));
            // Cửa sổ tự do xếp nửa / một phần tư màn hình cũng sát cạnh như ô ở Desktop 2.
            let tiled = !fullscreen && !maximized && (!floating || snap.is_some());
            let resizing = self.resizing == Some(id);
            if let Some(tl) = w.toplevel() {
                tl.with_pending_state(|s| {
                    s.size = Some(rect.size);
                    // Báo cho app biết nó đang được xếp sát cạnh: bỏ bóng đổ, bỏ bo góc. Cửa sổ tự do
                    // thì không (app GTK vẽ lại bóng đổ, bo góc như bình thường).
                    for st in [
                        xdg_toplevel::State::TiledLeft,
                        xdg_toplevel::State::TiledRight,
                        xdg_toplevel::State::TiledTop,
                        xdg_toplevel::State::TiledBottom,
                    ] {
                        if tiled {
                            s.states.set(st);
                        } else {
                            s.states.unset(st);
                        }
                    }
                    for (st, on) in [
                        (xdg_toplevel::State::Maximized, maximized),
                        (xdg_toplevel::State::Resizing, resizing),
                        (xdg_toplevel::State::Fullscreen, fullscreen),
                    ] {
                        if on {
                            s.states.set(st);
                        } else {
                            s.states.unset(st);
                        }
                    }
                });
                // Lần configure đầu được gửi khi app commit lần đầu (xem `wayland::xdg_shell`).
                if tl.is_initial_configure_sent() {
                    tl.send_pending_configure();
                }
            }
            // Vị trí trong Space là góc phần cửa sổ thật (không tính bóng đổ app tự vẽ).
            self.space.map_element(w, rect.loc, false);
        }

        self.update_keyboard_focus();
        self.refresh_scales();
        self.broadcast();
    }

    /// Hẹn xếp lại cửa sổ ở cuối vòng sự kiện này. Dùng trong lúc kéo chuột: khi đó Smithay đang
    /// giữ khoá của chuột, mà `arrange` có thể hỏi vị trí chuột (đang khoá màn hình) và sẽ treo.
    /// Nhiều lần hẹn trong một vòng chỉ xếp một lần.
    pub fn arrange_soon(&mut self) {
        if self.arrange_queued {
            return;
        }
        self.arrange_queued = true;
        self.loop_handle.insert_idle(|data| {
            data.state.arrange_queued = false;
            data.state.arrange();
        });
    }

    /// Bề mặt layer-shell lớp Overlay/Top đang xin giữ bàn phím độc quyền (ví dụ trung tâm điều
    /// khiển của thanh bar khi mở).
    fn exclusive_layer(&self) -> Option<WlSurface> {
        self.space.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            map.layers()
                .filter(|l| matches!(l.layer(), Layer::Overlay | Layer::Top))
                .filter(|l| !crate::render::elements::hidden_layer(l, self.bar_hidden()))
                .find(|l| l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive)
                .map(|l| l.wl_surface().clone())
        })
    }

    /// Chuyển bàn phím cho đúng chỗ: chương trình khoá (đang khoá), bề mặt layer-shell xin giữ bàn
    /// phím, rồi mới tới cửa sổ đang chọn.
    pub fn update_keyboard_focus(&mut self) {
        let keyboard = self.seat.get_keyboard().expect("bàn phím");
        let target = if self.lock.active() {
            self.lock_focus()
        } else if let Some(layer) = self.exclusive_layer() {
            Some(layer)
        } else if grabbed_except_ime(&keyboard) {
            // Menu (popup) đang giữ bàn phím thì để yên, nếu không menu sẽ mất phím và tự đóng.
            // Bộ gõ giữ bàn phím suốt lúc ô nhập liệu bật: vẫn đổi focus như thường.
            return;
        } else {
            self.desks
                .focused()
                .and_then(|id| self.desks.window(id))
                .and_then(|w| w.toplevel())
                .map(|t| t.wl_surface().clone())
        };
        if keyboard.current_focus() != target {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Đặt lại vị trí một cửa sổ sau khi app commit (viền của app có thể đổi theo kích thước mới).
    pub fn reposition(&mut self, id: WinId) {
        // Cửa sổ tự do đang toàn màn hình: đặt theo màn hình, không theo chỗ của nó ở Desktop 3.
        if self.desks.float_of(id).is_some() && !self.desks.is_fullscreen(id) {
            self.floating_committed(id);
            return;
        }
        let (Some(w), Some(rect)) = (self.desks.window(id).cloned(), self.desks.target(id)) else { return };
        if self.space.element_location(&w).is_some_and(|loc| loc != rect.loc) {
            self.space.map_element(w, rect.loc, false);
        }
    }

    /// Cửa sổ tự do (Desktop 3 hoặc lớp nổi) vừa vẽ: cập nhật cỡ thật (lần đầu thì đặt vào chỗ
    /// trống; hộp thoại thì vào giữa cửa sổ cha). Vị trí đổi thì xếp lại cả desktop, vì đặt riêng
    /// một cửa sổ sẽ đưa nó lên trên cùng, sai thứ tự chồng.
    fn floating_committed(&mut self, id: WinId) {
        let Some(w) = self.desks.window(id).cloned() else { return };
        let size = w.geometry().size;
        // Mô hình tính theo khung: cộng thêm thanh tiêu đề của compositor (nếu có).
        let top = self.deco_top(id);
        let (fw, fh) = (size.w, if size.h > 0 { size.h + top } else { 0 });
        let area = float_area(self.usable_rect());
        // Desktop 3 đang ẩn: chỉ ghi lần vẽ đầu (để biết cỡ app chọn). Các lần khác có thể là cỡ cũ
        // từ desktop trước, chưa theo cỡ mới (app chưa nhận configure khi đang ẩn).
        if !self.desks.is_floating(id) {
            if self.desks.floating.geo(id).is_none() {
                self.desks.floating.committed(id, fw, fh, area);
            }
            return;
        }
        let parent = self.parent_frame(&w);
        let Some(f) = self.desks.float_of_mut(id) else { return };
        let first = f.geo(id).is_none();
        let mut changed = f.committed(id, fw, fh, area);
        if let (true, Some(p), Some(g)) = (first, parent, f.geo(id)) {
            // Hộp thoại mở lần đầu: vào giữa cửa sổ cha (vẫn giữ trong màn hình).
            f.move_to(id, p.loc.x + (p.size.w - g.w) / 2, p.loc.y + (p.size.h - g.h) / 2, area);
            changed = true;
        }
        let mapped = self.space.element_location(&w);
        let wanted = self.desks.float_of(id).and_then(|f| f.geo(id)).map(|g| Point::from((g.x, g.y + top)));
        if changed || (mapped.is_some() && mapped != wanted) {
            self.arrange();
        }
    }

    /// Khung đang hiện của cửa sổ cha (hộp thoại), nếu cửa sổ cha đang hiện.
    fn parent_frame(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let parent = window.toplevel()?.parent()?;
        let pid = self.desks.id_of(&parent)?;
        let pw = self.desks.window(pid)?;
        let loc = self.space.element_location(pw)?;
        let size = pw.geometry().size;
        let top = self.deco_top(pid);
        Some(Rectangle::new((loc.x, loc.y - top).into(), (size.w, size.h + top).into()))
    }

    /// Chuyển cửa sổ sang desktop `to`.
    pub fn move_window(&mut self, id: WinId, to: Desk) {
        let usable = self.usable_rect();
        self.desks.move_to(id, to, usable);
    }
}
