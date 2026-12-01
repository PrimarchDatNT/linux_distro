//! Cho app vẽ chữ giống bên KDE: đồng bộ thiết lập khử răng cưa chữ của KDE (`kdeglobals`:
//! `XftAntialias`, `XftSubPixel`, `XftHintStyle`, chỉnh ở System Settings → Fonts) sang chỗ app đọc
//! khi chạy trong phiên này:
//!
//! - app GTK, Chromium, Electron (Brave, Slack, VS Code): gsettings `org.gnome.desktop.interface`
//!   (portal Settings của phiên này đọc từ đó). Trong Plasma, Chromium dùng giao diện Qt nên đọc
//!   thẳng thiết lập KDE; ở đây nó dùng GTK, nên thiếu bước này thì chữ bị khử răng cưa xám, mảnh
//!   hơn bên KDE (đo được: 0 điểm ảnh viền màu thay vì vài nghìn);
//! - app X11 (qua xwayland-satellite): tài nguyên Xft (`xrdb`), như Plasma làm lúc vào phiên.
//!
//! App Qt (konsole, Dolphin…) đọc thẳng `kdeglobals` qua plasma-integration, không cần gì thêm.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// Thiết lập chữ đọc từ `kdeglobals`, đã đổi sang tên gsettings và Xft.
#[derive(Clone, Debug, PartialEq)]
pub struct FontSettings {
    /// gsettings `font-antialiasing`: `none`, `grayscale`, `rgba`.
    pub antialiasing: &'static str,
    /// gsettings `font-rgba-order` (và Xft.rgba): `rgb`, `bgr`, `vrgb`, `vbgr`.
    pub rgba_order: &'static str,
    /// gsettings `font-hinting`: `none`, `slight`, `medium`, `full`.
    pub hinting: &'static str,
}

impl FontSettings {
    /// Đọc nhóm `[General]` của `kdeglobals`. `None` nếu KDE chưa đặt gì (giữ nguyên mặc định).
    pub fn from_kdeglobals(text: &str) -> Option<Self> {
        let mut general = false;
        let (mut aa, mut sub, mut hint) = (None, None, None);
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                general = line == "[General]";
                continue;
            }
            let Some((k, v)) = line.split_once('=').filter(|_| general) else { continue };
            match k.trim() {
                "XftAntialias" => aa = Some(v.trim() == "true"),
                "XftSubPixel" => sub = Some(v.trim().to_string()),
                "XftHintStyle" => hint = Some(v.trim().to_string()),
                _ => {}
            }
        }
        if aa.is_none() && sub.is_none() && hint.is_none() {
            return None;
        }
        let order = match sub.as_deref() {
            Some("bgr") => Some("bgr"),
            Some("vrgb") => Some("vrgb"),
            Some("vbgr") => Some("vbgr"),
            Some("rgb") => Some("rgb"),
            _ => None,
        };
        let antialiasing = match (aa, order) {
            (Some(false), _) => "none",
            (_, Some(_)) => "rgba",
            _ => "grayscale",
        };
        let hinting = match hint.as_deref() {
            Some("hintnone") => "none",
            Some("hintmedium") => "medium",
            Some("hintfull") => "full",
            _ => "slight",
        };
        Some(Self { antialiasing, rgba_order: order.unwrap_or("rgb"), hinting })
    }

    /// Lệnh shell đặt gsettings (chỉ khi khác, để không đánh thức app vô ích).
    pub fn gsettings_command(&self) -> String {
        let set = |key: &str, value: &str| {
            format!(
                "[ \"$(gsettings get org.gnome.desktop.interface {key})\" = \"'{value}'\" ] || gsettings set org.gnome.desktop.interface {key} '{value}'"
            )
        };
        [set("font-antialiasing", self.antialiasing), set("font-rgba-order", self.rgba_order), set("font-hinting", self.hinting)].join("; ")
    }

    /// Tài nguyên Xft cho app X11.
    pub fn xft_resources(&self) -> String {
        let aa = if self.antialiasing == "none" { 0 } else { 1 };
        let rgba = if self.antialiasing == "rgba" { self.rgba_order } else { "none" };
        let hint = if self.hinting == "none" { "hintnone".to_string() } else { format!("hint{}", self.hinting) };
        format!(
            "Xft.antialias: {aa}\nXft.hinting: {}\nXft.hintstyle: {hint}\nXft.rgba: {rgba}\nXft.lcdfilter: lcddefault\n",
            u8::from(self.hinting != "none")
        )
    }
}

/// Đồng bộ lúc vào phiên (gọi sau khi xwayland-satellite đã chạy, `DISPLAY` đã đặt).
#[cfg(target_os = "linux")]
pub fn sync_from_kde(spawn: impl Fn(&str)) {
    let path = crate::config::dir().and_then(|d| d.parent().map(|c| c.join("kdeglobals")));
    let Some(settings) = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| FontSettings::from_kdeglobals(&t)) else {
        return;
    };
    if crate::apps::program_exists("gsettings") {
        spawn(&settings.gsettings_command());
    }
    if crate::apps::program_exists("xrdb") && std::env::var_os("DISPLAY").is_some() {
        // Xwayland có thể chưa sẵn sàng ngay: thử lại vài lần.
        let res = settings.xft_resources().replace('\n', "\\n");
        spawn(&format!("for i in 1 2 3 4 5 6 7 8 9 10; do printf '{res}' | xrdb -merge 2>/dev/null && break; sleep 0.5; done"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_kde_subpixel_settings() {
        let kde = "[General]\nXftAntialias=true\nXftHintStyle=hintslight\nXftSubPixel=rgb\nfont=Noto Sans,12\n[KDE]\nXftSubPixel=bgr\n";
        let s = FontSettings::from_kdeglobals(kde).unwrap();
        assert_eq!(s, FontSettings { antialiasing: "rgba", rgba_order: "rgb", hinting: "slight" });
        assert!(s.gsettings_command().contains("gsettings set org.gnome.desktop.interface font-antialiasing 'rgba'"));
        assert!(s.xft_resources().contains("Xft.rgba: rgb\n"));
        assert!(s.xft_resources().contains("Xft.hintstyle: hintslight\n"));
    }

    #[test]
    fn grayscale_none_and_missing() {
        let gray = FontSettings::from_kdeglobals("[General]\nXftAntialias=true\nXftSubPixel=none\n").unwrap();
        assert_eq!(gray.antialiasing, "grayscale");
        assert!(gray.xft_resources().contains("Xft.rgba: none"));
        let off = FontSettings::from_kdeglobals("[General]\nXftAntialias=false\nXftHintStyle=hintfull\n").unwrap();
        assert_eq!((off.antialiasing, off.hinting), ("none", "full"));
        assert!(off.xft_resources().contains("Xft.antialias: 0"));
        assert_eq!(FontSettings::from_kdeglobals("[General]\nfont=Noto Sans\n"), None, "KDE chưa đặt gì");
        assert_eq!(FontSettings::from_kdeglobals(""), None);
    }
}
