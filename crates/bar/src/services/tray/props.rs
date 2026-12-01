//! Đọc thuộc tính của app trong khay (StatusNotifierItem) và cây menu (com.canonical.dbusmenu) từ
//! giá trị D-Bus. Không nói chuyện với D-Bus, có test, chạy được trên mọi máy.

use std::collections::HashMap;

use ui_kit::Icon;
use zvariant::{OwnedValue, Value};

use crate::model::tray::{MenuItem, Status, Toggle, TrayItem};
use crate::services::zv::{as_bool, as_i32, as_string, bytes, unwrap};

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
/// tên: việc tìm theme biểu tượng do `worker` làm).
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

#[cfg(test)]
mod tests {
    use super::*;
    use zvariant::{Array, Dict, Signature, StructureBuilder};

    #[test]
    fn mnemonics_are_removed() {
        assert_eq!(strip_mnemonic("_Thoát"), "Thoát");
        assert_eq!(strip_mnemonic("Mở __cửa sổ"), "Mở _cửa sổ");
        assert_eq!(strip_mnemonic("Không có"), "Không có");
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
}
