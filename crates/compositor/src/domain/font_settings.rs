//! Một thiết lập chữ cho cả phiên: chữ của TRE và chữ của mọi app khử răng cưa cùng một kiểu.
//!
//! Nguồn: thiết lập chữ của KDE (`kdeglobals`: `XftAntialias`, `XftSubPixel`, `XftHintStyle`, chỉnh
//! ở System Settings → Text & Fonts). KDE chưa đặt gì thì theo cách xếp điểm con mà màn hình đầu tiên
//! báo qua DRM (không báo thì R, G, B ngang, như terminal của Zed). Lúc vào phiên compositor chép
//! thiết lập này sang chỗ từng loại app đọc:
//!
//! - chữ của TRE (thanh bar, thanh tiêu đề, màn khoá, màn đăng nhập): biến `TRE_TEXT_AA` mà
//!   `textrender` đọc ([`FontSettings::text_aa_env`]);
//! - app Qt (konsole, Dolphin…), Chromium, Electron và mọi app đọc fontconfig: một tệp fontconfig
//!   riêng của TRE ([`FontSettings::fontconfig_conf`]);
//! - app GTK, Chromium, Electron (Brave, Slack, VS Code): gsettings `org.gnome.desktop.interface`
//!   (portal Settings của phiên này đọc từ đó). Trong Plasma, Chromium dùng giao diện Qt nên đọc
//!   thẳng thiết lập KDE; ở đây nó dùng GTK, nên thiếu bước này thì chữ bị khử răng cưa xám, mảnh
//!   hơn bên KDE (đo được: 0 điểm ảnh viền màu thay vì vài nghìn);
//! - app X11 (qua xwayland-satellite): tài nguyên Xft (`xrdb`), như Plasma làm lúc vào phiên.
//!
//! Ngoài ra FreeType làm dày nét chữ ([`FREETYPE_DEFAULT`]) để chữ của app đậm như chữ của TRE và
//! của Zed.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// Biến môi trường FreeType đọc thuộc tính lúc khởi động (`FREETYPE_PROPERTIES`).
pub const FREETYPE_ENV: &str = "FREETYPE_PROPERTIES";

/// Giá trị mặc định của [`FREETYPE_ENV`] trong phiên TRE (người dùng đã tự đặt thì giữ nguyên).
///
/// Qt chỉ trộn chữ có chỉnh gamma với font dạng CFF (`QFontEngineFT::expectsGammaCorrectedBlending`
/// trả về `stemDarkeningDriver`); font TrueType như RobotoMono, Noto Sans thì trộn thẳng theo độ phủ,
/// nên chữ sáng trên nền tối mảnh hơn chữ của Zed và của TRE (trộn kiểu DirectWrite). Đo trên lapHP
/// (RobotoMono Nerd Font Medium 16 px, chữ sáng trên nền tối, lượng mực của nét): Zed 681, konsole
/// 625; bộ hinting tự động của FreeType làm dày nét mức mặc định 661, mức 450 (dưới đây) 683.
/// Qt đã dùng bộ hinting tự động với `hintslight`, nên chỉ cần bật làm dày nét.
pub const FREETYPE_DEFAULT: &str = "autofitter:no-stem-darkening=0 autofitter:darkening-parameters=500,450,1000,450,1667,450,2333,0";

/// Tên tệp fontconfig của TRE trong `~/.config/fontconfig/conf.d/` (fontconfig đọc thư mục này
/// trước `~/.config/fontconfig/fonts.conf`, nên luật người dùng hay KDE ghi ở đó vẫn được ưu tiên).
pub const FONTCONFIG_FILE: &str = "90-tre-text.conf";

/// Cách xếp điểm con của một màn hình (DRM báo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subpixels {
    HorizontalRgb,
    HorizontalBgr,
    VerticalRgb,
    VerticalBgr,
    /// Màn không báo, hoặc không có điểm con (OLED, máy chiếu): như Zed, coi là R, G, B ngang.
    Unknown,
}

/// Thiết lập chữ, theo tên gsettings và Xft.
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
    /// Thiết lập của phiên: của KDE (`kdeglobals`), KDE chưa đặt gì thì theo màn hình.
    pub fn effective(kdeglobals: Option<&str>, screen: Subpixels) -> Self {
        kdeglobals.and_then(Self::from_kdeglobals).unwrap_or_else(|| Self::for_screen(screen))
    }

    /// Đọc nhóm `[General]` của `kdeglobals`. `None` nếu KDE chưa đặt gì.
    pub fn from_kdeglobals(text: &str) -> Option<Self> {
        let (mut aa, mut sub, mut hint) = (None, None, None);
        for e in platform::keyfile::entries(text).filter(|e| e.group == "General" && e.locale.is_none()) {
            match e.key {
                "XftAntialias" => aa = Some(e.value == "true"),
                "XftSubPixel" => sub = Some(e.value.to_string()),
                "XftHintStyle" => hint = Some(e.value.to_string()),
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

    /// Mặc định theo màn hình: khử răng cưa điểm con đúng thứ tự màn báo, hinting nhẹ (như mặc định
    /// của fontconfig).
    pub fn for_screen(screen: Subpixels) -> Self {
        let rgba_order = match screen {
            Subpixels::HorizontalBgr => "bgr",
            Subpixels::VerticalRgb => "vrgb",
            Subpixels::VerticalBgr => "vbgr",
            Subpixels::HorizontalRgb | Subpixels::Unknown => "rgb",
        };
        Self { antialiasing: "rgba", rgba_order, hinting: "slight" }
    }

    /// Giá trị `TRE_TEXT_AA` cho chữ của TRE; `None` là giữ mặc định của `textrender` (R, G, B ngang).
    /// `textrender` chưa vẽ được điểm con xếp dọc hay chữ không khử răng cưa: dùng khử răng cưa xám.
    pub fn text_aa_env(&self) -> Option<&'static str> {
        match (self.antialiasing, self.rgba_order) {
            ("rgba", "rgb") => None,
            ("rgba", "bgr") => Some("bgr"),
            _ => Some("gray"),
        }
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
        format!(
            "Xft.antialias: {}\nXft.hinting: {}\nXft.hintstyle: {}\nXft.rgba: {}\nXft.lcdfilter: lcddefault\n",
            u8::from(self.antialiasing != "none"),
            u8::from(self.hinting != "none"),
            self.hint_style(),
            self.rgba()
        )
    }

    /// Lệnh chép tài nguyên Xft vào X server của phiên. Xwayland có thể chưa nhận kết nối ngay: thử
    /// lại vài lần.
    pub fn xrdb_command(&self) -> String {
        let res = self.xft_resources().replace('\n', "\\n");
        format!("for i in 1 2 3 4 5 6 7 8 9 10; do printf '{res}' | xrdb -merge 2>/dev/null && break; sleep 0.5; done")
    }

    /// Tệp fontconfig ([`FONTCONFIG_FILE`]): cách khử răng cưa, thứ tự điểm con và hinting.
    pub fn fontconfig_conf(&self) -> String {
        let assign = |name: &str, value: String| format!("  <edit mode=\"assign\" name=\"{name}\">{value}</edit>\n");
        let mut edits = assign("antialias", format!("<bool>{}</bool>", self.antialiasing != "none"));
        edits += &assign("rgba", format!("<const>{}</const>", self.rgba()));
        edits += &assign("hinting", format!("<bool>{}</bool>", self.hinting != "none"));
        edits += &assign("hintstyle", format!("<const>{}</const>", self.hint_style()));
        format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
             <!-- TRE ghi lúc vào phiên, theo thiết lập chữ của KDE (System Settings → Text & Fonts); KDE\n     \
             chưa đặt thì theo màn hình. Đừng sửa tệp này: đổi trong KDE, hoặc thêm luật vào\n     \
             ~/.config/fontconfig/fonts.conf (fontconfig đọc tệp đó sau tệp này). -->\n\
             <fontconfig>\n <match target=\"font\">\n{edits} </match>\n</fontconfig>\n"
        )
    }

    /// Thứ tự điểm con kiểu fontconfig, Xft (`none` khi không khử răng cưa điểm con).
    fn rgba(&self) -> &'static str {
        if self.antialiasing == "rgba" { self.rgba_order } else { "none" }
    }

    /// Kiểu hinting của fontconfig, Xft.
    fn hint_style(&self) -> &'static str {
        match self.hinting {
            "none" => "hintnone",
            "medium" => "hintmedium",
            "full" => "hintfull",
            _ => "hintslight",
        }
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
        assert!(s.xrdb_command().contains("printf 'Xft.antialias: 1\\nXft.hinting: 1\\n"));
        assert!(s.xrdb_command().contains("| xrdb -merge"));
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

    #[test]
    fn kde_wins_over_the_screen() {
        let kde_gray = "[General]\nXftSubPixel=none\n";
        assert_eq!(FontSettings::effective(Some(kde_gray), Subpixels::HorizontalBgr).antialiasing, "grayscale");
        // KDE chưa đặt (hoặc không có kdeglobals, như tài khoản của màn đăng nhập): theo màn hình.
        assert_eq!(FontSettings::effective(Some("[General]\nfont=Noto Sans\n"), Subpixels::HorizontalBgr).rgba_order, "bgr");
        assert_eq!(FontSettings::effective(None, Subpixels::Unknown), FontSettings::for_screen(Subpixels::HorizontalRgb));
        assert_eq!(FontSettings::for_screen(Subpixels::VerticalBgr).rgba_order, "vbgr");
    }

    #[test]
    fn tre_text_follows_the_same_choice() {
        let tre = |kde: &str, screen| FontSettings::effective(Some(kde), screen).text_aa_env();
        assert_eq!(tre("", Subpixels::HorizontalRgb), None, "mặc định của textrender");
        assert_eq!(tre("", Subpixels::Unknown), None);
        assert_eq!(tre("", Subpixels::HorizontalBgr), Some("bgr"));
        assert_eq!(tre("", Subpixels::VerticalRgb), Some("gray"));
        assert_eq!(tre("[General]\nXftSubPixel=rgb\n", Subpixels::HorizontalBgr), None, "KDE nói RGB");
        assert_eq!(tre("[General]\nXftSubPixel=none\n", Subpixels::HorizontalRgb), Some("gray"), "KDE tắt điểm con");
        assert_eq!(tre("[General]\nXftAntialias=false\n", Subpixels::HorizontalRgb), Some("gray"));
        // textrender hiểu các giá trị này.
        for v in ["bgr", "gray"] {
            assert_ne!(textrender::Settings::parse(Some(v), None, None), textrender::Settings::RECOMMENDED);
        }
    }

    #[test]
    fn fontconfig_file() {
        let rgb = FontSettings::for_screen(Subpixels::HorizontalRgb).fontconfig_conf();
        assert!(rgb.starts_with("<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig"));
        assert!(rgb.contains("<edit mode=\"assign\" name=\"rgba\"><const>rgb</const></edit>"));
        assert!(rgb.contains("name=\"antialias\"><bool>true</bool>"));
        assert!(rgb.contains("name=\"hintstyle\"><const>hintslight</const>"));
        assert!(rgb.trim_end().ends_with("</fontconfig>"));
        let gray = FontSettings::from_kdeglobals("[General]\nXftSubPixel=none\nXftHintStyle=hintnone\n").unwrap().fontconfig_conf();
        assert!(gray.contains("<const>none</const>") && gray.contains("name=\"hinting\"><bool>false</bool>"));
        let off = FontSettings::from_kdeglobals("[General]\nXftAntialias=false\n").unwrap().fontconfig_conf();
        assert!(off.contains("name=\"antialias\"><bool>false</bool>"));
    }

    #[test]
    fn freetype_default_is_well_formed() {
        // FreeType đọc "module:thuộc-tính=giá-trị", cách nhau bằng dấu cách; darkening-parameters là
        // 4 cặp (x, y) với x tăng dần.
        let parts: Vec<&str> = FREETYPE_DEFAULT.split(' ').collect();
        assert_eq!(parts[0], "autofitter:no-stem-darkening=0");
        let params: Vec<i32> = parts[1].strip_prefix("autofitter:darkening-parameters=").unwrap().split(',').map(|v| v.parse().unwrap()).collect();
        assert_eq!(params.len(), 8);
        assert!(params.chunks(2).map(|p| p[0]).collect::<Vec<_>>().windows(2).all(|w| w[0] < w[1]));
    }
}
