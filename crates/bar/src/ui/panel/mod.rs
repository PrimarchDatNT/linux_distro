//! Trung tâm điều khiển: bảng mở từ thanh bar (bấm nhóm biểu tượng trạng thái hoặc đồng hồ).
//!
//! - Trang chính: ô bật/tắt Wi-Fi và Bluetooth (bấm vòng tròn để bật/tắt, bấm phần còn lại để mở
//!   danh sách), thanh trượt âm lượng và độ sáng, pin, lịch tháng, hàng nút nguồn.
//! - Trang Wi-Fi: các mạng tìm thấy, bấm để kết nối, mạng có mật khẩu thì hiện ô nhập ngay dưới.
//! - Trang Bluetooth: thiết bị đã ghép đôi (bấm để kết nối/ngắt), thiết bị mới (bấm để ghép đôi).
//! - Trang Night Light: công tắc, thanh trượt nhiệt độ màu, lịch.
//! - Trang Clipboard: lịch sử clipboard (`clipboard.rs`).
//! - Trang Display: tỉ lệ, tần số quét, độ phân giải của từng màn hình (`display.rs`).
//! - Trang Accent color: màu nhấn của theme, chọn trong bảng hay tự gõ mã (`accent.rs`).
//! - Trang Windows: mọi cửa sổ của desktop đang xem, mở bằng bấm phải vào nút ở hai đầu dải tab
//!   (`windows.rs`).
//! - Menu của một tab (bấm phải vào tab, bung ngay dưới tab, hẹp hơn bảng): tên, tiêu đề cửa sổ,
//!   chuyển sang desktop khác, thu nhỏ, đóng (`tab_menu.rs`).
//!
//! File này chỉ vẽ (CPU, textrender) và cho biết vùng bấm; dùng chung cho bản chạy thật và bản xem
//! trước PNG. Toạ độ tính bằng pixel logic, nhân `scale` khi vẽ.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod accent;
pub mod clipboard;
mod display;
mod main_page;
mod pages;
mod tab_menu;
mod windows;

use std::ops::{Deref, DerefMut};

use chrono::NaiveDate;
use textrender::{Canvas, Renderer};
use ui_kit::palette::{accent, LINE, MUTED, RED, SURFACE};
use ui_kit::{Painter, Region};

use crate::model::player::Player;
use crate::model::system::System;
use crate::model::tray::{MenuItem, TrayItem};
use crate::ui::bar::Fonts;
use crate::ui::glyphs::I_LOCK;
use ui_kit::lucide;

pub use ui_kit::hit_test;
pub use pages::{NIGHT_MAX, NIGHT_MIN};

/// Bề rộng bảng, pixel logic.
pub const WIDTH: f32 = 360.0;
/// Bề rộng menu của một tab.
pub const MENU_WIDTH: f32 = 260.0;
pub(super) const PAD: f32 = 14.0;
/// Bo góc của bảng.
pub const RADIUS: f32 = 12.0;

pub(super) const I_RIGHT: &str = lucide::CHEVRON_RIGHT;
pub(super) const I_LEFT: &str = lucide::CHEVRON_LEFT;
pub(super) const I_CHECK: &str = lucide::CHECK;
pub(super) const I_REFRESH: &str = lucide::REFRESH_CW;
pub(super) use crate::ui::glyphs::I_BOLT;

/// Trang đang xem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    Wifi,
    Bluetooth,
    /// Menu của một app trong khay (`Ui::tray_key`).
    Tray,
    NightLight,
    Clipboard,
    Display,
    Accent,
    Windows,
    /// Menu của tab cửa sổ `Ui::tab_menu`.
    TabMenu,
}

impl Page {
    /// Bề rộng của bảng khi mở trang này.
    pub fn width(self) -> f32 {
        if self == Page::TabMenu { MENU_WIDTH } else { WIDTH }
    }
}

/// Việc trong menu của một tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAction {
    MoveTo(u8),
    Minimize,
    Close,
    /// Đóng mọi cửa sổ của cùng app.
    CloseApp,
}

/// Trang Clipboard đang xem gì.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ClipView {
    #[default]
    List,
    /// Mã QR của mục này (vị trí trong lịch sử).
    Qr(usize),
    Edit,
}

/// Nút nguồn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    /// Khoá rồi tắt màn hình (bấm phím, chạm chuột thì sáng lại).
    ScreenOff,
    Logout,
    Suspend,
    Reboot,
    PowerOff,
}

impl Power {
    pub(super) const ALL: [Power; 6] = [Power::Lock, Power::ScreenOff, Power::Logout, Power::Suspend, Power::Reboot, Power::PowerOff];

    pub(super) fn icon(self) -> &'static str {
        match self {
            Power::Lock => I_LOCK,
            Power::ScreenOff => lucide::MONITOR_OFF,
            Power::Logout => lucide::LOG_OUT,
            Power::Suspend => lucide::MOON,
            Power::Reboot => lucide::ROTATE_CW,
            Power::PowerOff => lucide::POWER,
        }
    }

    /// Việc nguy hiểm (mất việc đang làm) thì phải bấm hai lần.
    pub fn needs_confirm(self) -> bool {
        matches!(self, Power::Logout | Power::Reboot | Power::PowerOff)
    }

    pub(super) fn confirm_text(self) -> &'static str {
        match self {
            Power::Logout => "Click again to log out",
            Power::Reboot => "Click again to restart",
            _ => "Click again to shut down",
        }
    }
}

/// Chỗ bấm trong bảng.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelHit {
    WifiToggle,
    WifiOpen,
    BtToggle,
    BtOpen,
    Mute,
    /// Thanh trượt âm lượng: giá trị lấy theo vị trí con trỏ.
    Volume,
    Brightness,
    MonthPrev,
    MonthNext,
    MonthToday,
    Power(Power),
    Back,
    /// Công tắc bật/tắt ở đầu trang Wi-Fi/Bluetooth.
    Switch,
    /// Tìm lại mạng / tìm thiết bị.
    Scan,
    Network(usize),
    PasswordConnect,
    PasswordCancel,
    Device(usize),
    /// Một app trong mục "Background apps" (chỉ số trong danh sách khay).
    TrayItem(usize),
    /// Một mục trong menu của app.
    MenuItem(i32),
    /// Nút của ô "đang phát".
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    /// Ô Night Light: vòng tròn bật/tắt, phần còn lại mở trang của nó.
    NightToggle,
    NightOpen,
    /// Thanh trượt nhiệt độ màu ban đêm.
    NightTemp,
    /// Ô Clipboard: mở lịch sử.
    ClipOpen,
    /// Một mục trong lịch sử (vị trí trong lịch sử, không phải trong danh sách đã lọc).
    ClipItem(usize),
    /// Nút × của một mục.
    ClipDelete(usize),
    /// Xoá hết lịch sử trừ mục đã ghim (bấm hai lần).
    ClipClear,
    /// Nút ghim / mã QR / sửa của một mục (vị trí trong lịch sử).
    ClipStar(usize),
    ClipQr(usize),
    ClipEdit(usize),
    /// Lọc: mọi mục / chỉ mục đã ghim.
    ClipShowAll,
    ClipShowStarred,
    /// Trang mã QR: chép mã ra dạng ảnh.
    ClipQrCopy,
    /// Trang sửa: lưu / huỷ.
    ClipEditSave,
    ClipEditCancel,
    /// Trang Windows: chuyển tới / đóng một cửa sổ.
    Window(u64),
    WindowClose(u64),
    /// Một mục trong menu của tab.
    TabMenu(TabAction),
    /// Ô Display: mở trang của nó.
    DisplayOpen,
    /// Nút − (`false`) / + (`true`) tỉ lệ của màn hình thứ `.0` trong danh sách.
    DisplayScale(usize, bool),
    /// Chọn tần số quét (mHz) ở độ phân giải đang dùng của màn hình thứ `.0`.
    DisplayRate(usize, i32),
    /// Chọn độ phân giải (rộng, cao) cho màn hình thứ `.0`.
    DisplayResolution(usize, i32, i32),
    /// Giữ / quay lại chế độ vừa đổi.
    DisplayKeep,
    DisplayRevert,
    /// Ô Accent color: mở trang của nó.
    AccentOpen,
    /// Một màu trong bảng chọn sẵn (`palette::ACCENT_PRESETS`).
    AccentPreset(usize),
    /// Ô gõ mã màu, nút áp dụng mã đang gõ.
    AccentField,
    AccentApply,
}

/// Một vùng bấm được (pixel logic, gốc là góc trên trái của bảng).
pub type PRegion = Region<PanelHit>;

/// Tỉ lệ (0 tới 1) của điểm `x` trên thanh trượt của vùng `region`.
pub fn slider_value(region: &PRegion, x: f32) -> f32 {
    let (x0, x1) = (region.x0 + SLIDER_INSET, region.x1 - SLIDER_INSET);
    ((x - x0) / (x1 - x0)).clamp(0.0, 1.0)
}

pub(super) const SLIDER_INSET: f32 = 8.0;

/// Trạng thái giao diện của bảng (không phải trạng thái máy).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ui {
    pub page: Page,
    /// Lệch bao nhiêu tháng so với tháng hiện tại.
    pub month: i32,
    pub hover: Option<PanelHit>,
    /// Đang nhập mật khẩu cho mạng này, và số ký tự đã gõ (mật khẩu không bao giờ vào phần vẽ).
    pub password: Option<(String, usize)>,
    /// Nút nguồn đang chờ bấm lần hai.
    pub confirm: Option<Power>,
    /// App đang xem menu (trang `Page::Tray`).
    pub tray_key: Option<String>,
    /// Đường vào menu con: id các mục đã bấm, từ gốc.
    pub menu_path: Vec<i32>,
    /// Bảng mở thẳng vào một trang con (Super+V): Esc đóng bảng luôn, không về trang chính.
    pub direct: bool,
    /// Trang Clipboard: chữ đang gõ để tìm, mục đang chọn (trong danh sách đã lọc), dòng đầu đang
    /// thấy, nút xoá hết đang chờ bấm lần hai.
    pub clip_query: String,
    pub clip_selected: usize,
    pub clip_scroll: usize,
    pub clip_confirm_clear: bool,
    /// Trang Clipboard đang xem danh sách, mã QR của một mục, hay đang sửa một mục.
    pub clip_view: ClipView,
    /// Chỉ hiện mục đã ghim.
    pub clip_starred: bool,
    /// Đang sửa (khi `clip_view` là `Edit`).
    pub clip_edit: Option<crate::model::editor::Editor>,
    /// Lời báo ngắn dưới trang (vừa chép mã QR…).
    pub clip_note: Option<String>,
    /// Cửa sổ của menu tab đang mở (trang `TabMenu`).
    pub tab_menu: Option<u64>,
    /// Trang Display: vừa đổi chế độ, còn chừng này giây để giữ (compositor tự quay lại khi hết).
    pub display_confirm: Option<u32>,
    /// Trang Display: lần đổi vừa rồi không được (lời compositor báo).
    pub display_error: Option<String>,
    /// Trang Accent color: mã màu đang gõ (không có `#`), `None` khi không gõ.
    pub accent_input: Option<String>,
}

/// Dữ liệu khác của bảng ngoài trạng thái máy, khay, trình phát nhạc.
pub struct Extra<'a> {
    pub clip: &'a crate::model::clipboard::History,
    /// Compositor có ext-data-control (bar đọc được clipboard).
    pub clip_available: bool,
    pub night: &'a ipc::NightLight,
    /// Các màn hình compositor báo (trang Display).
    pub outputs: &'a [ipc::OutputInfo],
    /// Cửa sổ, tên app, biểu tượng app (trang Windows).
    pub state: &'a ipc::State,
    pub names: &'a std::collections::HashMap<String, String>,
    pub icons: &'a std::collections::HashMap<String, Option<ui_kit::Icon>>,
}

/// Các mục của menu con đang xem, theo `path` (id các mục từ gốc).
pub fn submenu<'a>(menu: &'a [MenuItem], path: &[i32]) -> &'a [MenuItem] {
    let mut cur = menu;
    for id in path {
        match cur.iter().find(|m| m.id == *id) {
            Some(m) => cur = &m.children,
            None => break,
        }
    }
    cur
}

/// Ảnh của bảng và các vùng bấm.
pub struct Drawn {
    pub canvas: Canvas,
    pub regions: Vec<PRegion>,
    /// Bề rộng, chiều cao bảng, pixel logic.
    pub width: f32,
    pub height: f32,
}

/// Bút vẽ của bảng: vẽ như [`Painter`], ghi lại vùng bấm, biết chỗ đang rê chuột.
pub(super) struct PanelPainter<'a> {
    p: Painter<'a>,
    regions: Vec<PRegion>,
    hover: Option<PanelHit>,
}

impl<'a> Deref for PanelPainter<'a> {
    type Target = Painter<'a>;

    fn deref(&self) -> &Painter<'a> {
        &self.p
    }
}

impl DerefMut for PanelPainter<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.p
    }
}

impl PanelPainter<'_> {
    pub(super) fn region(&mut self, x: f32, y: f32, w: f32, h: f32, hit: PanelHit) {
        self.regions.push(Region::rect(x, y, w, h, hit));
    }

    pub(super) fn hovered(&self, hit: PanelHit) -> bool {
        self.hover == Some(hit)
    }

    /// Đường kẻ ngang hết bề rộng bảng (trừ lề).
    pub(super) fn separator(&mut self, y: f32) {
        let k = self.scale;
        let t = k.round().max(1.0) as u32;
        self.canvas.fill_rect((PAD * k).round() as i32, (y * k).round() as i32, ((WIDTH - 2.0 * PAD) * k).round() as u32, t, LINE);
    }
}



/// Vẽ bảng điều khiển ở tỉ lệ `scale` cho trạng thái máy `sys`, khay `tray` (kèm menu của app
/// đang xem, nếu đã lấy về) và giao diện `ui`; `today` để vẽ lịch.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    fonts: &mut Fonts,
    sys: &System,
    tray: &[TrayItem],
    menu: Option<&[MenuItem]>,
    player: Option<&Player>,
    extra: &Extra,
    ui: &Ui,
    today: NaiveDate,
    scale: f32,
) -> Drawn {
    let k = scale;
    // Vẽ lên một ảnh đủ cao rồi cắt theo chiều cao thật.
    let width = ui.page.width();
    let mut canvas = Canvas::new((width * k).round() as u32, (1100.0 * k).round() as u32, SURFACE);
    let mut p = PanelPainter { p: Painter::new(&mut canvas, k), regions: Vec::new(), hover: ui.hover };
    let Fonts { regular, bold } = fonts;
    let y = match ui.page {
        Page::Main => main_page::main_page(&mut p, regular, bold, sys, tray, player, extra, ui, today),
        Page::Wifi => pages::wifi_page(&mut p, regular, bold, sys, ui),
        Page::Bluetooth => pages::bt_page(&mut p, regular, bold, sys, ui),
        Page::Tray => pages::tray_page(&mut p, regular, bold, tray, menu, ui),
        Page::NightLight => pages::night_page(&mut p, regular, bold, extra.night),
        Page::Clipboard => clipboard::clipboard_page(&mut p, regular, bold, extra.clip, extra.clip_available, ui),
        Page::Display => display::display_page(&mut p, regular, bold, extra.outputs, ui),
        Page::Accent => accent::accent_page(&mut p, regular, bold, ui),
        Page::Windows => windows::windows_page(&mut p, regular, bold, extra.state, extra.names, extra.icons),
        Page::TabMenu => tab_menu::tab_menu(&mut p, regular, bold, extra, ui),
    };
    let height = y.ceil();
    let regions = std::mem::take(&mut p.regions);
    let h_px = ((height * k).round() as u32).max(1);
    let canvas = canvas.crop(0, 0, canvas.width, h_px);
    Drawn { canvas, regions, width, height }
}



/// Dòng trạng thái ở cuối bảng: việc đang làm, hoặc kết quả việc vừa làm.
pub(super) fn status_line(p: &mut PanelPainter, r: &mut Renderer, sys: &System, y: &mut f32) {
    let line = match (&sys.busy, &sys.message) {
        (Some(busy), _) => Some((busy.clone(), MUTED)),
        (None, Some((text, error))) => Some((text.clone(), if *error { RED } else { accent() })),
        _ => None,
    };
    if let Some((text, color)) = line {
        let text = p.fit(r, &text, 11.0, WIDTH - 2.0 * PAD);
        p.centered(r, &text, 11.0, WIDTH / 2.0, *y + 16.0, color);
        *y += 26.0;
    }
}
























#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_prefer_small_buttons() {
        let regions = [Region::rect(10.0, 10.0, 40.0, 40.0, PanelHit::WifiToggle), Region::rect(0.0, 0.0, 160.0, 60.0, PanelHit::WifiOpen)];
        assert_eq!(hit_test(&regions, 20.0, 20.0), Some(PanelHit::WifiToggle));
        assert_eq!(hit_test(&regions, 100.0, 20.0), Some(PanelHit::WifiOpen));
        assert_eq!(hit_test(&regions, 200.0, 20.0), None);
        let track = Region::rect(40.0, 0.0, 216.0, 32.0, PanelHit::Volume);
        assert_eq!(slider_value(&track, 48.0), 0.0);
        assert_eq!(slider_value(&track, 148.0), 0.5);
        assert_eq!(slider_value(&track, 500.0), 1.0);
    }
}
