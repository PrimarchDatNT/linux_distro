//! Phần Wayland (smithay-client-toolkit) của thanh bar: các `*Handler` của sctk cho `Bar` (bề mặt,
//! màn hình, layer-shell, bàn phím, chuột). File này chỉ chuyển sự kiện sang các hàm của `Bar` ở
//! các file bên cạnh.


use smithay_client_toolkit::compositor::CompositorHandler;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};

use platform::input::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};

use crate::ui::bar::{self as bar_ui, Hit};
use crate::ui::panel::{self};
use crate::model::scroll::axis_amount;
use crate::model::tray::TrayAction;

use super::*;
use super::surfaces::fill_transparent;

impl Bar {
    /// Phím (bấm hoặc lặp khi giữ) cho bề mặt đang giữ bàn phím: menu ứng dụng nếu đang mở, không
    /// thì trung tâm điều khiển.
    fn key(&mut self, event: &KeyEvent) {
        if self.launcher.is_some() {
            self.launcher_key(event);
        } else {
            self.panel_key(event);
        }
    }
}

impl CompositorHandler for Bar {
    /// Tỉ lệ nguyên, chỉ dùng khi compositor không có fractional-scale.
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        let factor = factor.max(1) as f32;
        if self.fractional.is_none() && factor != self.scale {
            self.scale = factor;
            self.draw();
            self.draw_panel();
            self.draw_osd();
            self.draw_launcher();
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Bar {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Bar {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if layer == &self.layer {
            self.exit = true;
        } else if self.osd.as_ref().is_some_and(|v| &v.layer == layer) {
            self.close_osd();
        } else if self.launcher.as_ref().is_some_and(|v| &v.layer == layer || &v.catcher == layer) {
            self.close_launcher();
        } else {
            self.close_panel();
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if layer == &self.layer {
            self.width = if configure.new_size.0 > 0 { configure.new_size.0 } else { 1280 };
            self.configured = true;
            self.draw();
            return;
        }
        if let Some(view) = self.osd.as_mut().filter(|v| &v.layer == layer) {
            view.configured = true;
            self.draw_osd();
            return;
        }
        if let Some(view) = self.launcher.as_mut().filter(|v| &v.layer == layer) {
            view.configured = true;
            self.draw_launcher();
            return;
        }
        if let Some(view) = self.launcher.as_ref().filter(|v| &v.catcher == layer) {
            fill_transparent(&mut self.pool, &view.catcher, view.catcher_viewport.as_ref(), configure.new_size);
            return;
        }
        let Some(view) = self.panel.as_mut() else { return };
        if layer == &view.layer {
            view.configured = true;
            self.draw_panel();
        } else if layer == &view.catcher {
            fill_transparent(&mut self.pool, &view.catcher, view.catcher_viewport.as_ref(), configure.new_size);
        }
    }
}

impl SeatHandler for Bar {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.clip_attach(&seat);
    }

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            // Lặp phím khi giữ (sctk tự đếm giờ, gọi hàm này), cho cả menu ứng dụng lẫn trung tâm điều khiển.
            let repeat = Box::new(|bar: &mut Bar, _: &wl_keyboard::WlKeyboard, event: KeyEvent| bar.key(&event));
            self.keyboard = self.seat_state.get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(), repeat).ok();
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Bar {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        mods: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = mods;
    }
}

impl PointerHandler for Bar {
    fn pointer_frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            let (x, y) = (event.position.0 as f32, event.position.1 as f32);
            if &event.surface == self.layer.wl_surface() {
                match event.kind {
                    PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                        let hover = bar_ui::hit_test(&self.regions, x);
                        if hover != self.hover {
                            self.hover = hover;
                            self.draw();
                        }
                    }
                    PointerEventKind::Leave { .. } => {
                        if self.hover.take().is_some() {
                            self.draw();
                        }
                    }
                    PointerEventKind::Press { button, .. } => match bar_ui::hit_test(&self.regions, x) {
                        Some(Hit::Tray(i)) => self.tray_click(i, button, x, qh),
                        // Bấm phải vào nút ở hai đầu dải tab: danh sách mọi cửa sổ.
                        Some(Hit::TabsBack | Hit::TabsForward) if button == BTN_RIGHT => self.toggle_windows(qh),
                        // Bấm giữa vào tab: đóng cửa sổ (như tab của trình duyệt).
                        Some(Hit::Tab(id)) if button == BTN_MIDDLE => self.link.send(ipc::Command::Close { id }),
                        // Bấm phải vào tab (cả nút đóng của nó): menu của cửa sổ, bung dưới tab.
                        Some(Hit::Tab(id) | Hit::Close(id)) if button == BTN_RIGHT => {
                            let x0 = self.regions.iter().find(|r| r.hit == Hit::Tab(id)).map_or(x, |r| r.x0);
                            self.open_tab_menu(id, x0, qh);
                        }
                        Some(hit) if button == BTN_LEFT => self.click(hit, qh),
                        _ => {}
                    },
                    // Lăn chuột trên dải tab đang phải cuộn: mỗi nấc một tab (bàn di chuột: cộng dồn).
                    PointerEventKind::Axis { vertical, horizontal, .. }
                        if self.tab_page > 0
                            && matches!(bar_ui::hit_test(&self.regions, x), Some(Hit::Tab(_) | Hit::TabsBack | Hit::TabsForward)) =>
                    {
                        let amount = axis_amount(vertical.value120, vertical.discrete, vertical.absolute)
                            + axis_amount(horizontal.value120, horizontal.discrete, horizontal.absolute);
                        self.tab_scroll_acc += amount / 120.0;
                        let steps = self.tab_scroll_acc.trunc();
                        if steps != 0.0 {
                            self.tab_scroll_acc -= steps;
                            self.tab_scroll = (self.tab_scroll as i64 + steps as i64).max(0) as usize;
                            self.draw();
                            self.hover = bar_ui::hit_test(&self.regions, x);
                        }
                    }
                    PointerEventKind::Axis { vertical, horizontal, .. } => {
                        // Cuộn chuột trên biểu tượng app: chuyển cho app (ví dụ đổi âm lượng).
                        if let Some(Hit::Tray(i)) = bar_ui::hit_test(&self.regions, x) {
                            if let Some(item) = self.tray_items.get(i) {
                                let amount = [vertical, horizontal].map(|a| axis_amount(a.value120, a.discrete, a.absolute));
                                for (delta, horizontal) in self.tray_scroll.add(&item.key, amount) {
                                    self.tray.send(TrayAction::Scroll { key: item.key.clone(), delta, horizontal });
                                }
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if let Some(view) = self.launcher.as_ref() {
                if &event.surface == view.catcher.wl_surface() {
                    // Bấm ra ngoài menu: đóng.
                    if matches!(event.kind, PointerEventKind::Press { .. }) {
                        self.close_launcher();
                        return;
                    }
                    continue;
                }
                if &event.surface == view.layer.wl_surface() {
                    match event.kind {
                        PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                            let hover = self.menu.row_at(y);
                            if hover != self.menu.hover {
                                self.menu.hover = hover;
                                self.draw_launcher();
                            }
                        }
                        PointerEventKind::Leave { .. } => {
                            if self.menu.hover.take().is_some() {
                                self.draw_launcher();
                            }
                        }
                        PointerEventKind::Press { button: BTN_LEFT, .. } => {
                            if let Some(pos) = self.menu.row_at(y) {
                                self.launch(pos);
                                return;
                            }
                        }
                        PointerEventKind::Axis { vertical, .. } => {
                            // Một nấc bánh xe (hoặc khoảng 15 đơn vị bàn di chuột) là một dòng.
                            self.menu_scroll += axis_amount(vertical.value120, vertical.discrete, vertical.absolute) / 120.0;
                            let rows = self.menu_scroll.trunc();
                            if rows != 0.0 {
                                self.menu_scroll -= rows;
                                self.menu.scroll_by(rows as i32);
                                self.menu.hover = self.menu.row_at(y);
                                self.draw_launcher();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
            }
            let Some(view) = self.panel.as_mut() else { continue };
            if &event.surface == view.catcher.wl_surface() {
                // Bấm ra ngoài bảng: đóng.
                if matches!(event.kind, PointerEventKind::Press { .. }) {
                    self.close_panel();
                    return;
                }
                continue;
            }
            if &event.surface != view.layer.wl_surface() {
                continue;
            }
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    if let Some(region) = view.slider {
                        self.slide(region, x);
                        continue;
                    }
                    let hover = panel::hit_test(&view.regions, x, y);
                    if hover != self.ui.hover {
                        self.ui.hover = hover;
                        self.draw_panel();
                    }
                }
                PointerEventKind::Leave { .. } => {
                    view.slider = None;
                    if self.ui.hover.take().is_some() {
                        self.draw_panel();
                    }
                }
                PointerEventKind::Press { button: BTN_LEFT, .. } => {
                    if let Some(hit) = panel::hit_test(&view.regions, x, y) {
                        self.panel_click(hit, x);
                    }
                }
                PointerEventKind::Release { button: BTN_LEFT, .. } => view.slider = None,
                // Cuộn danh sách clipboard: một nấc bánh xe (hoặc chừng 15 đơn vị bàn di chuột) là một dòng.
                PointerEventKind::Axis { vertical, .. } if self.ui.page == panel::Page::Clipboard => {
                    self.clip_scroll_acc += axis_amount(vertical.value120, vertical.discrete, vertical.absolute) / 120.0;
                    let rows = self.clip_scroll_acc.trunc();
                    if rows != 0.0 {
                        self.clip_scroll_acc -= rows;
                        let len = self.clip_results().len();
                        panel::clipboard::scroll(&mut self.ui, len, rows as i32);
                        self.draw_panel();
                        if let Some(view) = self.panel.as_ref() {
                            self.ui.hover = panel::hit_test(&view.regions, x, y);
                        }
                        self.draw_panel();
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for Bar {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Bar);

impl ProvidesRegistryState for Bar {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Bar);
