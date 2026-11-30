//! Trình phát nhạc qua MPRIS (`org.mpris.MediaPlayer2.*` trên D-Bus): mô hình, chọn trình phát để
//! điều khiển, và việc làm khi bấm phím. Phần nói chuyện D-Bus ở mpris.rs.
//!
//! Cách chọn và cách làm theo KDE (plasma-workspace, libkmpris):
//!
//! - multiplexer.cpp: bám trình phát đang chọn; trình khác bắt đầu phát chỉ giành quyền khi trình
//!   đang chọn không phát. Trình đang chọn thôi phát thì chuyển sang trình đầu tiên đang phát, không
//!   có thì giữ nguyên. Trình đang chọn tắt thì lấy trình đầu tiên đang phát, hoặc trình đầu tiên.
//! - kded/mprisservice.cpp: phím Play đang phát thì Pause, không thì Play; Pause chỉ dừng; Stop,
//!   Next, Previous, tua ±5 giây; trình phát không cho phép việc đó thì thôi.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Arc;

use zvariant::{OwnedValue, Value};

use crate::traymodel::{Icon, as_bool, as_string, unwrap};

/// Tên trên bus của mọi trình phát bắt đầu bằng chuỗi này.
pub const PREFIX: &str = "org.mpris.MediaPlayer2.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    #[default]
    Stopped,
}

/// Một trình phát (Spotify, Firefox, mpv…).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    /// Tên trên bus, ví dụ `org.mpris.MediaPlayer2.spotify`.
    pub name: String,
    /// Tên app (thuộc tính Identity), ví dụ "Spotify".
    pub identity: String,
    pub status: Playback,
    pub title: String,
    pub artist: String,
    /// Địa chỉ ảnh bìa (`mpris:artUrl`), và ảnh đã đọc (mpris.rs đọc ở luồng phụ).
    pub art_url: String,
    pub art: Option<Arc<Icon>>,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub can_control: bool,
}

impl Player {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), ..Default::default() }
    }

    /// Tên để hiện: Identity, không có thì phần sau `org.mpris.MediaPlayer2.` (bỏ `.instance…`).
    pub fn display_name(&self) -> String {
        if !self.identity.is_empty() {
            return self.identity.clone();
        }
        let short = self.name.strip_prefix(PREFIX).unwrap_or(&self.name);
        short.split('.').next().unwrap_or(short).to_string()
    }

    /// Cập nhật từ thuộc tính của giao diện `org.mpris.MediaPlayer2.Player`.
    pub fn apply(&mut self, props: &HashMap<String, OwnedValue>) {
        for (key, v) in props {
            let v: &Value = v;
            match key.as_str() {
                "PlaybackStatus" => {
                    self.status = match as_string(v).as_deref() {
                        Some("Playing") => Playback::Playing,
                        Some("Paused") => Playback::Paused,
                        _ => Playback::Stopped,
                    }
                }
                "Metadata" => {
                    let (title, artist, art_url) = metadata(v);
                    self.title = title;
                    self.artist = artist;
                    if art_url != self.art_url {
                        self.art_url = art_url;
                        self.art = None;
                    }
                }
                "CanPlay" => self.can_play = as_bool(v).unwrap_or(false),
                "CanPause" => self.can_pause = as_bool(v).unwrap_or(false),
                "CanGoNext" => self.can_next = as_bool(v).unwrap_or(false),
                "CanGoPrevious" => self.can_prev = as_bool(v).unwrap_or(false),
                "CanSeek" => self.can_seek = as_bool(v).unwrap_or(false),
                "CanControl" => self.can_control = as_bool(v).unwrap_or(false),
                _ => {}
            }
        }
    }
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

/// Trình phát mẫu cho ảnh xem trước (`bar --preview-panel`): ảnh bìa là một dải màu.
pub fn sample_player() -> Player {
    let size = 96u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let t = (x + y) as f32 / (2 * size) as f32;
            rgba.extend([(0x90 as f32 * (1.0 - t) + 0x47 as f32 * t) as u8, (0x59 as f32 * (1.0 - t) + 0x85 as f32 * t) as u8, (0xc8 as f32 * (1.0 - t) + 0xeb as f32 * t) as u8, 255]);
        }
    }
    Player {
        name: format!("{PREFIX}spotify"),
        identity: "Spotify".into(),
        status: Playback::Playing,
        title: "Nắng ấm xa dần".into(),
        artist: "Sơn Tùng M-TP".into(),
        art_url: "file:///tmp/bia.jpg".into(),
        art: Some(Arc::new(Icon { w: size, h: size, rgba })),
        can_play: true,
        can_pause: true,
        can_next: true,
        can_prev: true,
        can_seek: true,
        can_control: true,
    }
}

/// Việc làm với trình phát đang chọn (phím trên bàn phím).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    PlayPause,
    Pause,
    Stop,
    Next,
    Previous,
    /// Tua, micro giây (dương là tới).
    Seek(i64),
}

/// Lời gọi D-Bus cho việc `cmd` (tên phương thức, và độ tua nếu là Seek); `None` nếu trình phát
/// không cho phép (như KDE: kiểm tra CanPlay, CanPause, CanGoNext…).
pub fn method_for(cmd: Command, p: &Player) -> Option<(&'static str, Option<i64>)> {
    match cmd {
        Command::PlayPause if p.status == Playback::Playing => p.can_pause.then_some(("Pause", None)),
        Command::PlayPause => p.can_play.then_some(("Play", None)),
        Command::Pause => p.can_pause.then_some(("Pause", None)),
        Command::Stop => p.can_control.then_some(("Stop", None)),
        Command::Next => p.can_next.then_some(("Next", None)),
        Command::Previous => p.can_prev.then_some(("Previous", None)),
        Command::Seek(us) => p.can_seek.then_some(("Seek", Some(us))),
    }
}

/// Các trình phát đang mở và trình đang chọn (như KDE Multiplexer).
#[derive(Default, Debug)]
pub struct Multiplexer {
    pub players: Vec<Player>,
    active: Option<String>,
}

impl Multiplexer {
    pub fn active(&self) -> Option<&Player> {
        let name = self.active.as_ref()?;
        self.players.iter().find(|p| &p.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Player> {
        self.players.iter_mut().find(|p| p.name == name)
    }

    fn playing(&self, name: &str) -> bool {
        self.players.iter().any(|p| p.name == name && p.status == Playback::Playing)
    }

    /// Một trình phát mới xuất hiện (đã đọc thuộc tính).
    pub fn add(&mut self, player: Player) {
        self.players.retain(|p| p.name != player.name);
        let take = match &self.active {
            None => true,
            Some(a) => !self.playing(a) && player.status == Playback::Playing,
        };
        if take {
            self.active = Some(player.name.clone());
        }
        self.players.push(player);
    }

    /// Một trình phát tắt.
    pub fn remove(&mut self, name: &str) {
        self.players.retain(|p| p.name != name);
        if self.active.as_deref() == Some(name) {
            self.active = None;
            self.evaluate();
        }
    }

    /// Thuộc tính của trình phát `name` đổi.
    pub fn update(&mut self, name: &str, props: &HashMap<String, OwnedValue>) {
        let Some(p) = self.get_mut(name) else { return };
        let before = p.status;
        p.apply(props);
        if p.status != before {
            self.status_changed(name);
        }
    }

    fn status_changed(&mut self, name: &str) {
        if self.active.as_ref().is_some_and(|a| self.playing(a)) {
            return; // trình đang chọn vẫn phát: giữ nguyên
        }
        if self.playing(name) {
            self.active = Some(name.to_string());
        } else {
            self.evaluate();
        }
    }

    fn evaluate(&mut self) {
        if let Some(p) = self.players.iter().find(|p| p.status == Playback::Playing) {
            self.active = Some(p.name.clone());
        } else if self.active.is_none() {
            self.active = self.players.first().map(|p| p.name.clone());
        }
        // Có trình đang chọn mà không ai phát: giữ trình đó.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, Value)]) -> HashMap<String, OwnedValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), OwnedValue::try_from(v.try_clone().unwrap()).unwrap())).collect()
    }

    fn player(name: &str, status: &str) -> Player {
        let mut p = Player::new(name);
        p.apply(&props(&[("PlaybackStatus", Value::from(status))]));
        p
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
        p.apply(&props(&[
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
    fn play_key_toggles_like_kde_and_respects_capabilities() {
        let mut p = player("org.mpris.MediaPlayer2.mpv", "Playing");
        p.can_play = true;
        p.can_pause = true;
        assert_eq!(method_for(Command::PlayPause, &p), Some(("Pause", None)));
        p.status = Playback::Paused;
        assert_eq!(method_for(Command::PlayPause, &p), Some(("Play", None)));
        assert_eq!(method_for(Command::Next, &p), None, "không cho bài tiếp thì thôi");
        p.can_seek = true;
        assert_eq!(method_for(Command::Seek(-5_000_000), &p), Some(("Seek", Some(-5_000_000))));
    }

    #[test]
    fn multiplexer_follows_kde_rules() {
        let mut m = Multiplexer::default();
        m.add(player("org.mpris.MediaPlayer2.a", "Paused"));
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.a", "trình đầu tiên được chọn");
        // Trình mới đang phát giành quyền khi trình đang chọn không phát.
        m.add(player("org.mpris.MediaPlayer2.b", "Playing"));
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.b");
        // b đang phát: a bắt đầu phát cũng không giành được.
        m.update("org.mpris.MediaPlayer2.a", &props(&[("PlaybackStatus", Value::from("Playing"))]));
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.b");
        // b dừng: chuyển sang trình đầu tiên đang phát (a).
        m.update("org.mpris.MediaPlayer2.b", &props(&[("PlaybackStatus", Value::from("Paused"))]));
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.a");
        // a cũng dừng: không ai phát, giữ a.
        m.update("org.mpris.MediaPlayer2.a", &props(&[("PlaybackStatus", Value::from("Paused"))]));
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.a");
        // a tắt: lấy trình đầu tiên còn lại.
        m.remove("org.mpris.MediaPlayer2.a");
        assert_eq!(m.active().unwrap().name, "org.mpris.MediaPlayer2.b");
        m.remove("org.mpris.MediaPlayer2.b");
        assert!(m.active().is_none());
    }
}
