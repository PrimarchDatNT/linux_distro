//! Phím âm lượng, độ sáng, micro và phát nhạc: đổi mức ngay trên giao diện (như KDE), gửi việc cho
//! luồng hệ thống / MPRIS, hiện bảng mức.

use std::time::Instant;



use crate::model::player::{Command as PlayerCommand, Playback, Player};
use crate::ui::glyphs;
use crate::ui::osd::{self, Osd};
use crate::model::system::Action;

use super::*;

/// Đoán trước trạng thái phát/dừng sau việc `cmd`, để giao diện đổi ngay (trình phát báo lại
/// trạng thái thật ngay sau đó).
pub(super) fn predict(p: &mut Player, cmd: PlayerCommand) {
    if let Some((method, _)) = crate::model::player::method_for(cmd, p) {
        p.status = match method {
            "Play" => Playback::Playing,
            "Pause" => Playback::Paused,
            "Stop" => Playback::Stopped,
            _ => p.status,
        };
    }
}

/// Bảng mức cho phím phát nhạc `key`: phát/dừng thì biểu tượng theo trạng thái của trình phát, phím
/// khác thì biểu tượng của việc vừa làm; tên bài, rồi "ca sĩ · app".
pub(super) fn player_osd(key: ipc::MediaKey, p: &Player) -> Osd {
    use ipc::MediaKey;
    let icon = match key {
        MediaKey::Next => glyphs::I_NEXT,
        MediaKey::Previous => glyphs::I_PREV,
        MediaKey::SeekForward => glyphs::I_FORWARD,
        MediaKey::SeekBackward => glyphs::I_BACKWARD,
        _ => match p.status {
            Playback::Playing => glyphs::I_PLAY,
            Playback::Paused => glyphs::I_PAUSE,
            Playback::Stopped => glyphs::I_STOP,
        },
    };
    let name = p.display_name();
    if p.title.is_empty() {
        return Osd::Media { icon, title: name, subtitle: p.artist.clone() };
    }
    let subtitle = [p.artist.as_str(), name.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    Osd::Media { icon, title: p.title.clone(), subtitle }
}

impl Bar {
    /// Phím phát nhạc: gửi việc cho trình phát đang chọn, hiện bảng mức với trạng thái đoán trước
    /// (trình phát báo lại trạng thái thật ngay sau đó).
    pub(super) fn player_key(&mut self, key: ipc::MediaKey) {
        use ipc::MediaKey;
        let Some(p) = self.player.as_mut() else {
            self.show_osd(Osd::no_player());
            return;
        };
        let cmd = match key {
            MediaKey::PlayPause => PlayerCommand::PlayPause,
            MediaKey::Pause => PlayerCommand::Pause,
            MediaKey::Stop => PlayerCommand::Stop,
            MediaKey::Next => PlayerCommand::Next,
            MediaKey::Previous => PlayerCommand::Previous,
            MediaKey::SeekForward => PlayerCommand::Seek(SEEK_US),
            MediaKey::SeekBackward => PlayerCommand::Seek(-SEEK_US),
            _ => return,
        };
        predict(p, cmd);
        let shown = player_osd(key, p);
        self.mpris.send(cmd);
        self.player_follow = Some((Instant::now() + OSD_TIMEOUT, key));
        self.show_osd(shown);
        self.draw_panel();
    }

    /// Luồng MPRIS báo trình phát đang chọn (hoặc thông tin của nó) đổi.
    pub(super) fn player_changed(&mut self, player: Option<Player>) {
        self.player = player;
        self.draw_panel();
        let Some((until, key)) = self.player_follow else { return };
        if Instant::now() > until || !self.osd.as_ref().is_some_and(|v| matches!(v.shown, Osd::Media { .. })) {
            self.player_follow = None;
            return;
        }
        let shown = match &self.player {
            Some(p) => player_osd(key, p),
            None => Osd::no_player(),
        };
        self.show_osd(shown);
    }

    /// Phím âm lượng / độ sáng (compositor chuyển qua IPC): đổi mức ngay trên giao diện, gửi việc
    /// cho backend, hiện bảng mức.
    pub(super) fn media_key(&mut self, press: ipc::KeyPress) {
        use ipc::MediaKey;
        if matches!(
            press.key,
            MediaKey::PlayPause
                | MediaKey::Pause
                | MediaKey::Stop
                | MediaKey::Next
                | MediaKey::Previous
                | MediaKey::SeekForward
                | MediaKey::SeekBackward
        ) {
            self.player_key(press.key);
            return;
        }
        let sys = &mut self.system;
        let shown = match press.key {
            MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute => match sys.audio.as_mut() {
                None => Osd::no_audio(),
                Some(a) => {
                    if press.key == MediaKey::Mute {
                        a.muted = !a.muted;
                        self.backend.send(Action::SetMute(a.muted));
                    } else {
                        let v = osd::next_volume(a.volume, press.key == MediaKey::VolumeUp, press.fine);
                        if (v - a.volume).abs() > 1e-4 {
                            a.volume = v;
                            self.backend.send(Action::SetVolume(v));
                        }
                        // Như KDE: chỉnh âm lượng thì còn tiếng là bật tiếng, về 0% là tắt tiếng.
                        let muted = v <= 0.0;
                        if muted != a.muted {
                            a.muted = muted;
                            self.backend.send(Action::SetMute(muted));
                        }
                    }
                    Osd::Volume { level: a.volume, muted: a.muted }
                }
            },
            MediaKey::MicMute => match sys.mic_muted {
                None => Osd::no_mic(),
                Some(m) => {
                    sys.mic_muted = Some(!m);
                    self.backend.send(Action::SetMicMute(!m));
                    Osd::Mic { muted: !m }
                }
            },
            MediaKey::PlayPause
            | MediaKey::Pause
            | MediaKey::Stop
            | MediaKey::Next
            | MediaKey::Previous
            | MediaKey::SeekForward
            | MediaKey::SeekBackward => return,
            MediaKey::BrightnessUp | MediaKey::BrightnessDown => match sys.brightness {
                None => Osd::no_backlight(),
                Some(b) => {
                    let v = osd::next_brightness(b, sys.backlight_max, press.key == MediaKey::BrightnessUp, press.fine);
                    if (v - b).abs() > 1e-4 {
                        sys.brightness = Some(v);
                        self.backend.send(Action::SetBrightness(v));
                    }
                    Osd::Brightness { level: v }
                }
            },
        };
        self.media_hold = Some(Instant::now() + MEDIA_HOLD);
        self.show_osd(shown);
        self.draw();
        self.draw_panel();
    }
}
