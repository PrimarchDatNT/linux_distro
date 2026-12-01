//! Khay ứng dụng chạy nền: mô hình (app, biểu tượng, menu) và phần đọc giá trị D-Bus của hai giao
//! thức StatusNotifierItem và com.canonical.dbusmenu. Phần nói chuyện với D-Bus nằm ở tray.rs
//! (chỉ Linux); module này chạy được trên mọi máy và có test.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;

use textrender::Canvas;
use zvariant::{OwnedValue, Value};

/// Trạng thái app báo cho khay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    /// Đang chạy nền, không cần chú ý (khay có thể ẩn).
    Passive,
    #[default]
    Active,
    /// Cần chú ý (tin nhắn mới…).
    NeedsAttention,
}

impl Status {
    pub fn parse(s: &str) -> Self {
        match s {
            "Passive" => Status::Passive,
            "NeedsAttention" => Status::NeedsAttention,
            _ => Status::Active,
        }
    }
}

/// Ảnh RGBA đã nhân với độ trong suốt (premultiplied), theo hàng.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Icon {
    /// Từ ảnh ARGB32 thứ tự byte mạng (big-endian) của StatusNotifierItem (IconPixmap).
    pub fn from_argb_be(w: i32, h: i32, data: &[u8]) -> Option<Self> {
        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        if w == 0 || h == 0 || data.len() < (w * h * 4) as usize {
            return None;
        }
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for px in data.chunks_exact(4).take((w * h) as usize) {
            let (a, r, g, b) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
            rgba.extend_from_slice(&[(r * a / 255) as u8, (g * a / 255) as u8, (b * a / 255) as u8, a as u8]);
        }
        Some(Self { w, h, rgba })
    }

    /// Từ ảnh RGBA thường (chưa nhân độ trong suốt), ví dụ PNG.
    pub fn from_straight_rgba(w: u32, h: u32, mut rgba: Vec<u8>) -> Option<Self> {
        if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
            return None;
        }
        rgba.truncate((w * h * 4) as usize);
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = (*c as u32 * a / 255) as u8;
            }
        }
        Some(Self { w, h, rgba })
    }
}

/// Một app trong khay.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrayItem {
    /// Tên dịch vụ như watcher ghi (`:1.42` hoặc `:1.42/đường/dẫn`); dùng làm khoá.
    pub key: String,
    pub id: String,
    pub title: String,
    pub status: Status,
    pub icon: Option<Icon>,
    pub tooltip: String,
    /// Có menu (dbusmenu).
    pub has_menu: bool,
    /// App chỉ có menu, bấm trái cũng là mở menu.
    pub item_is_menu: bool,
}

impl TrayItem {
    /// Tên để hiện: tiêu đề, không có thì Id.
    pub fn name(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.tooltip.is_empty() {
            &self.tooltip
        } else {
            &self.id
        }
    }
}

/// Dấu ở đầu mục menu bật/tắt được.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Toggle {
    #[default]
    None,
    Check(bool),
    Radio(bool),
}

/// Một mục menu (dbusmenu).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub toggle: Toggle,
    pub children: Vec<MenuItem>,
}

/// Việc người dùng làm với khay.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayAction {
    /// Bấm trái: mở cửa sổ của app.
    Activate { key: String, x: i32, y: i32 },
    /// Bấm giữa.
    Secondary { key: String, x: i32, y: i32 },
    /// Cuộn chuột: `delta` theo quy ước của KDE, 120 mỗi nấc, dương khi cuộn lên (hoặc sang trái).
    Scroll { key: String, delta: i32, horizontal: bool },
    /// Lấy menu của app (trả về qua `TrayUpdate::Menu`).
    OpenMenu { key: String },
    /// Bấm một mục menu.
    MenuEvent { key: String, id: i32 },
}

/// Tin từ luồng khay gửi về giao diện.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayUpdate {
    Items(Vec<TrayItem>),
    Menu { key: String, items: Vec<MenuItem> },
    /// Đã gọi Activate (bấm trái) cho app của tiến trình `pid`.
    Activated { pid: u32 },
}

/// Bỏ lớp "variant trong variant".
pub fn unwrap<'a, 'b>(v: &'b Value<'a>) -> &'b Value<'a> {
    match v {
        Value::Value(inner) => unwrap(inner),
        other => other,
    }
}

pub fn as_string(v: &Value) -> Option<String> {
    match unwrap(v) {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        _ => None,
    }
}

pub fn as_bool(v: &Value) -> Option<bool> {
    match unwrap(v) {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn as_i32(v: &Value) -> Option<i32> {
    match unwrap(v) {
        Value::I32(n) => Some(*n),
        Value::U32(n) => i32::try_from(*n).ok(),
        Value::I64(n) => i32::try_from(*n).ok(),
        Value::U8(n) => Some(*n as i32),
        _ => None,
    }
}

fn bytes(v: &Value) -> Vec<u8> {
    match unwrap(v) {
        Value::Array(a) => a.inner().iter().filter_map(|b| if let Value::U8(b) = unwrap(b) { Some(*b) } else { None }).collect(),
        _ => Vec::new(),
    }
}

/// IconPixmap `a(iiay)`: chọn ảnh có cỡ gần `want` nhất (ưu tiên lớn hơn hoặc bằng).
pub fn best_pixmap(v: &Value, want: u32) -> Option<Icon> {
    let Value::Array(list) = unwrap(v) else { return None };
    let mut icons: Vec<Icon> = list
        .inner()
        .iter()
        .filter_map(|e| {
            let Value::Structure(s) = unwrap(e) else { return None };
            let f = s.fields();
            if f.len() < 3 {
                return None;
            }
            Icon::from_argb_be(as_i32(&f[0])?, as_i32(&f[1])?, &bytes(&f[2]))
        })
        .collect();
    icons.sort_by_key(|i| {
        let d = i.w as i64 - want as i64;
        if d >= 0 { d } else { 10_000 - d }
    });
    icons.into_iter().next()
}

/// Nhãn menu: bỏ dấu `_` báo phím tắt (`_Thoát` → `Thoát`, `__` → `_`).
pub fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Một nút trong cây menu `(ia{sv}av)` của dbusmenu.
pub fn menu_node(v: &Value) -> Option<MenuItem> {
    let Value::Structure(s) = unwrap(v) else { return None };
    let f = s.fields();
    if f.len() < 3 {
        return None;
    }
    let id = as_i32(&f[0])?;
    let mut props: HashMap<String, &Value> = HashMap::new();
    if let Value::Dict(d) = unwrap(&f[1]) {
        for (k, val) in d.iter() {
            if let Some(k) = as_string(k) {
                props.insert(k, val);
            }
        }
    }
    let get_str = |k: &str| props.get(k).and_then(|v| as_string(v));
    let toggle_state = props.get("toggle-state").and_then(|v| as_i32(v)).unwrap_or(0) == 1;
    let toggle = match get_str("toggle-type").as_deref() {
        Some("checkmark") => Toggle::Check(toggle_state),
        Some("radio") => Toggle::Radio(toggle_state),
        _ => Toggle::None,
    };
    let children = match unwrap(&f[2]) {
        Value::Array(a) => a.inner().iter().filter_map(menu_node).collect(),
        _ => Vec::new(),
    };
    Some(MenuItem {
        id,
        label: strip_mnemonic(&get_str("label").unwrap_or_default()),
        enabled: props.get("enabled").and_then(|v| as_bool(v)).unwrap_or(true),
        visible: props.get("visible").and_then(|v| as_bool(v)).unwrap_or(true),
        separator: get_str("type").as_deref() == Some("separator"),
        toggle,
        children,
    })
}

/// Thuộc tính của một app (kết quả `Properties.GetAll`) thành `TrayItem` (chưa có biểu tượng theo
/// tên: việc tìm theme biểu tượng do tray.rs làm).
pub fn item_from_props(key: &str, props: &HashMap<String, OwnedValue>) -> TrayItem {
    let s = |k: &str| props.get(k).and_then(|v| as_string(v)).unwrap_or_default();
    let status = Status::parse(&s("Status"));
    let tooltip = props
        .get("ToolTip")
        .and_then(|v| match unwrap(v) {
            Value::Structure(st) if st.fields().len() >= 3 => as_string(&st.fields()[2]),
            _ => None,
        })
        .unwrap_or_default();
    let menu = s("Menu");
    let attention = status == Status::NeedsAttention;
    let pixmap_key = if attention && props.contains_key("AttentionIconPixmap") { "AttentionIconPixmap" } else { "IconPixmap" };
    TrayItem {
        key: key.to_string(),
        id: s("Id"),
        title: s("Title"),
        status,
        icon: props.get(pixmap_key).and_then(|v| best_pixmap(v, 48)),
        tooltip,
        has_menu: !menu.is_empty() && menu != "/" && menu != "/NO_DBUSMENU",
        item_is_menu: props.get("ItemIsMenu").and_then(|v| as_bool(v)).unwrap_or(false),
    }
}

/// Biểu tượng mẫu: hình vuông bo góc một màu, cho ảnh xem trước.
fn sample_icon(rgb: [u8; 3]) -> Icon {
    let n = 32u32;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = ((x as f32 - 15.5).abs() - 9.0, (y as f32 - 15.5).abs() - 9.0);
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 6.0;
            let a = (0.5 - d).clamp(0.0, 1.0);
            let a8 = (a * 255.0) as u32;
            rgba.extend_from_slice(&[(rgb[0] as u32 * a8 / 255) as u8, (rgb[1] as u32 * a8 / 255) as u8, (rgb[2] as u32 * a8 / 255) as u8, a8 as u8]);
        }
    }
    Icon { w: n, h: n, rgba }
}

/// App mẫu trong khay, cho ảnh xem trước.
pub fn sample_items() -> Vec<TrayItem> {
    let item = |key: &str, title: &str, rgb, status, menu| TrayItem {
        key: key.into(),
        id: title.to_lowercase(),
        title: title.into(),
        status,
        icon: Some(sample_icon(rgb)),
        tooltip: String::new(),
        has_menu: menu,
        item_is_menu: false,
    };
    vec![
        item(":1.20", "Telegram", [0x47, 0x85, 0xeb], Status::NeedsAttention, true),
        item(":1.21", "Steam", [0x90, 0x59, 0xc8], Status::Active, true),
        item(":1.22", "Discord", [0x58, 0x65, 0xf2], Status::Active, true),
        item(":1.23", "Fcitx Input Method", [0x41, 0xc7, 0x7c], Status::Passive, true),
    ]
}

/// Menu mẫu, cho ảnh xem trước.
pub fn sample_menu() -> Vec<MenuItem> {
    let m = |id, label: &str| MenuItem { id, label: label.into(), enabled: true, visible: true, ..Default::default() };
    vec![
        m(1, "Open Telegram"),
        MenuItem { id: 2, separator: true, visible: true, ..Default::default() },
        MenuItem { toggle: Toggle::Check(true), ..m(3, "Do not disturb") },
        MenuItem { children: vec![m(41, "Online"), m(42, "Away")], ..m(4, "Status") },
        MenuItem { enabled: false, ..m(5, "Update (none)") },
        MenuItem { id: 6, separator: true, visible: true, ..Default::default() },
        m(7, "Quit"),
    ]
}

/// Vẽ biểu tượng vào ô vuông `size` pixel tại (x, y) của `canvas`, thu nhỏ bằng cách lấy trung bình
/// vùng (mịn hơn lấy điểm gần nhất), trộn theo độ trong suốt.
pub fn draw_icon(canvas: &mut Canvas, icon: &Icon, x: i32, y: i32, size: u32) {
    draw_icon_faded(canvas, icon, x, y, size, 1.0);
}

/// Như `draw_icon`, với độ đậm `opacity` (0 = trong suốt, 1 = như ảnh gốc).
pub fn draw_icon_faded(canvas: &mut Canvas, icon: &Icon, x: i32, y: i32, size: u32, opacity: f32) {
    if size == 0 || opacity <= 0.0 {
        return;
    }
    let fade = (opacity.min(1.0) * 256.0) as u32;
    // Giữ tỉ lệ khung hình, căn giữa trong ô.
    let k = (size as f32 / icon.w as f32).min(size as f32 / icon.h as f32);
    let (dw, dh) = (((icon.w as f32 * k).round() as u32).max(1), ((icon.h as f32 * k).round() as u32).max(1));
    let (ox, oy) = (x + (size - dw) as i32 / 2, y + (size - dh) as i32 / 2);
    let (sx, sy) = (icon.w as f32 / dw as f32, icon.h as f32 / dh as f32);
    for dy in 0..dh {
        let py = oy + dy as i32;
        if py < 0 || py >= canvas.height as i32 {
            continue;
        }
        let (y0, y1) = ((dy as f32 * sy) as u32, (((dy + 1) as f32 * sy).ceil() as u32).min(icon.h).max(1));
        for dx in 0..dw {
            let px = ox + dx as i32;
            if px < 0 || px >= canvas.width as i32 {
                continue;
            }
            let (x0, x1) = ((dx as f32 * sx) as u32, (((dx + 1) as f32 * sx).ceil() as u32).min(icon.w).max(1));
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for yy in y0..y1.max(y0 + 1) {
                for xx in x0..x1.max(x0 + 1) {
                    let i = ((yy.min(icon.h - 1) * icon.w + xx.min(icon.w - 1)) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += icon.rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let a = acc[3] / n * fade / 256;
            if a == 0 {
                continue;
            }
            let o = ((py as u32 * canvas.width + px as u32) * 3) as usize;
            for c in 0..3 {
                let src = acc[c] / n * fade / 256;
                let dst = canvas.pixels[o + c] as u32;
                canvas.pixels[o + c] = (src + dst * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

/// Lượng cuộn của một trục theo đơn vị 120 mỗi nấc (dương = xuống/phải như Wayland). Bánh xe
/// chuột báo `value120` (seat bản 8 trở lên) hoặc `discrete`; bàn di chuột chỉ báo khoảng cách,
/// khoảng 15 đơn vị một nấc.
pub fn axis_amount(value120: i32, discrete: i32, absolute: f64) -> f64 {
    if value120 != 0 {
        value120 as f64
    } else if discrete != 0 {
        discrete as f64 * 120.0
    } else {
        absolute * 8.0
    }
}

/// Gom các lần cuộn trên một biểu tượng thành từng nấc trọn vẹn, để bàn di chuột (mỗi khung hình
/// một chút) không gửi cho app hàng chục lệnh mỗi giây.
#[derive(Default)]
pub struct ScrollAcc {
    key: Option<String>,
    acc: [f64; 2],
}

impl ScrollAcc {
    /// Cộng thêm `amount` = [dọc, ngang] (đơn vị của `axis_amount`) trên biểu tượng `key`; trả về
    /// các lệnh cuộn cần gửi, dạng (delta theo quy ước của `TrayAction::Scroll`, ngang?).
    pub fn add(&mut self, key: &str, amount: [f64; 2]) -> Vec<(i32, bool)> {
        if self.key.as_deref() != Some(key) {
            self.key = Some(key.to_string());
            self.acc = [0.0; 2];
        }
        let mut out = Vec::new();
        for (axis, horizontal) in [(0, false), (1, true)] {
            self.acc[axis] += amount[axis];
            let steps = (self.acc[axis] / 120.0).trunc();
            if steps != 0.0 {
                self.acc[axis] -= steps * 120.0;
                // Wayland: dương là xuống/phải; KDE: dương là lên/trái.
                out.push((-(steps as i32) * 120, horizontal));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_sends_whole_notches_with_kde_sign() {
        // Một nấc bánh xe xuống, seat mới (value120) hay cũ (discrete): một lệnh −120.
        assert_eq!(axis_amount(120, 0, 15.0), 120.0);
        assert_eq!(axis_amount(0, 1, 10.0), 120.0);
        let mut s = ScrollAcc::default();
        assert_eq!(s.add("a", [120.0, 0.0]), vec![(-120, false)]);
        assert_eq!(s.add("a", [-240.0, 0.0]), vec![(240, false)]);
        // Bàn di chuột: từng chút một, đủ một nấc mới gửi.
        let small = axis_amount(0, 0, 4.0);
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert!(s.add("a", [small, 0.0]).is_empty());
        assert_eq!(s.add("a", [small, 0.0]), vec![(-120, false)]);
        // Sang biểu tượng khác thì phần lẻ cũ bị bỏ; trục ngang tính riêng.
        assert!(s.add("a", [100.0, 0.0]).is_empty());
        assert!(s.add("b", [100.0, -120.0]) == vec![(120, true)]);
    }
    use zvariant::{Array, Dict, Signature, StructureBuilder};

    #[test]
    fn mnemonics_are_removed() {
        assert_eq!(strip_mnemonic("_Thoát"), "Thoát");
        assert_eq!(strip_mnemonic("Mở __cửa sổ"), "Mở _cửa sổ");
        assert_eq!(strip_mnemonic("Không có"), "Không có");
    }

    #[test]
    fn argb_pixmap_is_premultiplied() {
        // Một điểm đỏ nửa trong suốt: A=128, R=255.
        let icon = Icon::from_argb_be(1, 1, &[128, 255, 0, 0]).unwrap();
        assert_eq!(icon.rgba, vec![128, 0, 0, 128]);
        assert!(Icon::from_argb_be(2, 2, &[0; 4]).is_none(), "thiếu dữ liệu");
    }

    fn node<'a>(id: i32, props: Vec<(&str, Value<'a>)>, children: Vec<Value<'a>>) -> Value<'a> {
        let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
        for (k, v) in props {
            dict.append(Value::from(k.to_string()), Value::Value(Box::new(v))).unwrap();
        }
        let mut arr = Array::new(&Signature::Variant);
        for c in children {
            arr.append(Value::Value(Box::new(c))).unwrap();
        }
        Value::Structure(StructureBuilder::new().add_field(id).append_field(Value::Dict(dict)).append_field(Value::Array(arr)).build().unwrap())
    }

    #[test]
    fn dbusmenu_layout_tree() {
        let root = node(
            0,
            vec![("children-display", Value::from("submenu"))],
            vec![
                node(1, vec![("label", Value::from("_Mở Telegram"))], vec![]),
                node(2, vec![("type", Value::from("separator"))], vec![]),
                node(
                    3,
                    vec![("label", Value::from("Không làm phiền")), ("toggle-type", Value::from("checkmark")), ("toggle-state", Value::from(1i32))],
                    vec![],
                ),
                node(4, vec![("label", Value::from("Ẩn")), ("enabled", Value::from(false))], vec![]),
            ],
        );
        let m = menu_node(&root).unwrap();
        assert_eq!(m.children.len(), 4);
        assert_eq!(m.children[0].label, "Mở Telegram");
        assert!(m.children[1].separator);
        assert_eq!(m.children[2].toggle, Toggle::Check(true));
        assert!(!m.children[3].enabled);
    }

    #[test]
    fn icons_are_scaled_into_the_canvas() {
        // Ảnh 4×4 trắng đục, vẽ vào ô 2×2 trên nền đen.
        let icon = Icon { w: 4, h: 4, rgba: vec![255; 64] };
        let mut c = Canvas::new(4, 4, [0, 0, 0]);
        draw_icon(&mut c, &icon, 1, 1, 2);
        assert_eq!(&c.pixels[((1 * 4 + 1) * 3) as usize..][..3], &[255, 255, 255]);
        assert_eq!(&c.pixels[0..3], &[0, 0, 0]);
    }
}
