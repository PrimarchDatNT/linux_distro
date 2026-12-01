//! Đọc giá trị D-Bus (zvariant) mà app gửi: chuỗi, số, cờ, mảng byte, bỏ lớp variant lồng nhau.

use zvariant::Value;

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

pub fn bytes(v: &Value) -> Vec<u8> {
    match unwrap(v) {
        Value::Array(a) => a.inner().iter().filter_map(|b| if let Value::U8(b) = unwrap(b) { Some(*b) } else { None }).collect(),
        _ => Vec::new(),
    }
}

