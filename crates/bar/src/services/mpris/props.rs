//! Đọc thuộc tính MPRIS (giá trị D-Bus) vào mô hình trình phát. Không nói chuyện với D-Bus, có
//! test, chạy được trên mọi máy.

use std::collections::HashMap;

use zvariant::{OwnedValue, Value};

use crate::model::player::{Multiplexer, Playback, Player};
use crate::services::zv::{as_bool, as_string, unwrap};

/// Cập nhật trình phát `p` từ thuộc tính của giao diện `org.mpris.MediaPlayer2.Player`.
pub fn apply(p: &mut Player, props: &HashMap<String, OwnedValue>) {
    for (key, v) in props {
        let v: &Value = v;
        match key.as_str() {
            "PlaybackStatus" => {
                p.status = match as_string(v).as_deref() {
                    Some("Playing") => Playback::Playing,
                    Some("Paused") => Playback::Paused,
                    _ => Playback::Stopped,
                }
            }
            "Metadata" => {
                let (title, artist, art_url) = metadata(v);
                p.title = title;
                p.artist = artist;
                if art_url != p.art_url {
                    p.art_url = art_url;
                    p.art = None;
                }
            }
            "CanPlay" => p.can_play = as_bool(v).unwrap_or(false),
            "CanPause" => p.can_pause = as_bool(v).unwrap_or(false),
            "CanGoNext" => p.can_next = as_bool(v).unwrap_or(false),
            "CanGoPrevious" => p.can_prev = as_bool(v).unwrap_or(false),
            "CanSeek" => p.can_seek = as_bool(v).unwrap_or(false),
            "CanControl" => p.can_control = as_bool(v).unwrap_or(false),
            _ => {}
        }
    }
}

/// Thuộc tính của trình phát `name` đổi (tín hiệu PropertiesChanged).
pub fn update(m: &mut Multiplexer, name: &str, props: &HashMap<String, OwnedValue>) {
    m.update_with(name, |p| apply(p, props));
}

/// Tên bài, ca sĩ và địa chỉ ảnh bìa trong Metadata (`xesam:title` là chuỗi, `xesam:artist` là
/// danh sách chuỗi, `mpris:artUrl` là chuỗi).
fn metadata(v: &Value) -> (String, String, String) {
    let (mut title, mut artist, mut art) = (String::new(), String::new(), String::new());
    if let Value::Dict(d) = unwrap(v) {
        for (k, val) in d.iter() {
            match as_string(k).as_deref() {
                Some("xesam:title") => title = as_string(val).unwrap_or_default(),
                Some("xesam:artist") => {
                    artist = match unwrap(val) {
                        Value::Array(a) => a.inner().iter().filter_map(as_string).collect::<Vec<_>>().join(", "),
                        other => as_string(other).unwrap_or_default(),
                    }
                }
                Some("mpris:artUrl") => art = as_string(val).unwrap_or_default(),
                _ => {}
            }
        }
    }
    (title, artist, art)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, Value)]) -> HashMap<String, OwnedValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), OwnedValue::try_from(v.try_clone().unwrap()).unwrap())).collect()
    }

    #[test]
    fn reads_status_metadata_and_capabilities() {
        let meta: HashMap<&str, Value> = HashMap::from([
            ("xesam:title", Value::from("Nắng ấm xa dần")),
            ("xesam:artist", Value::from(vec!["Sơn Tùng M-TP", "Khác"])),
            ("mpris:length", Value::from(215_000_000i64)),
            ("mpris:artUrl", Value::from("file:///tmp/bia.jpg")),
        ]);
        let mut p = Player::new("org.mpris.MediaPlayer2.firefox.instance_1_42");
        apply(&mut p, &props(&[
            ("PlaybackStatus", Value::from("Playing")),
            ("Metadata", Value::from(meta)),
            ("CanGoNext", Value::from(true)),
            ("CanPause", Value::from(true)),
        ]));
        assert_eq!(p.status, Playback::Playing);
        assert_eq!(p.title, "Nắng ấm xa dần");
        assert_eq!(p.artist, "Sơn Tùng M-TP, Khác");
        assert_eq!(p.art_url, "file:///tmp/bia.jpg");
        assert!(p.can_next && p.can_pause && !p.can_prev);
        assert_eq!(p.display_name(), "firefox");
        p.identity = "Mozilla Firefox".into();
        assert_eq!(p.display_name(), "Mozilla Firefox");
    }

    #[test]
    fn status_changes_go_through_the_multiplexer() {
        let mut m = Multiplexer::default();
        m.add(Player::new("org.mpris.MediaPlayer2.a"));
        update(&mut m, "org.mpris.MediaPlayer2.a", &props(&[("PlaybackStatus", Value::from("Playing"))]));
        assert_eq!(m.active().unwrap().status, Playback::Playing);
    }
}
