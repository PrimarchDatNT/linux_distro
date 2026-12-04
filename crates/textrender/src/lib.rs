//! Bộ render chữ.
//!
//! Đường đi của một dòng chữ:
//!
//! 1. **Ghép chữ** bằng HarfRust (bản Rust của HarfBuzz): chọn glyph, đặt dấu tiếng Việt đúng chỗ.
//! 2. **Dựng nét** bằng Skrifa, có hoặc không có hinting (nắn nét theo lưới điểm ảnh).
//! 3. **Tô điểm ảnh** bằng zeno: khử răng cưa xám, hoặc theo điểm con LCD (R, G, B riêng).
//! 4. **Trộn màu** vào nền: trộn thẳng trên giá trị sRGB, trộn tuyến tính (đúng vật lý), hoặc kiểu
//!    DirectWrite (trộn trên sRGB với độ phủ đã chỉnh theo gamma và màu chữ).
//!
//! Kiểu mặc định ([`Settings::RECOMMENDED`]) làm giống terminal của Zed trên Linux, theo mã nguồn
//! Zed 1.31 (`gpui_wgpu`: `cosmic_text_system.rs`, `shaders.wgsl`, `shaders_subpixel.wgsl`): Zed
//! cũng ghép nét bằng Skrifa (qua swash) và tô bằng zeno, nên dùng đúng các tham số đó cho ra
//! cùng điểm ảnh. Xem [`Settings::ZED_LCD`].
//!
//! Hai cách dùng:
//!
//! - [`Canvas::draw_text`] vẽ thẳng lên ảnh có nền, dùng cho `font-lab`.
//! - [`Renderer`] có bộ nhớ đệm, tự xuống dòng và trả về ảnh độ phủ ([`Coverage`]) để giao
//!   diện tự tô màu và trộn trên GPU.
//!
//! Một `Renderer` có thể có font dự phòng ([`Renderer::with_fallback`]): ký tự font chính không
//! có (ví dụ biểu tượng Nerd Font khi chữ dùng Google Sans) lấy từ font dự phòng. Font biểu tượng
//! Lucide thêm bằng [`Renderer::with_icon_font`] để biểu tượng nằm giữa dòng chữ. Font biến thiên
//! chọn độ đậm bằng [`Font::with_variations`].

use std::collections::HashMap;
use std::path::Path;

use harfrust::{Buffer, ShapeOptions, ShaperFont};
use skrifa::{DrawMemory, GlyphId, HintOptions, PathSink, RasterTarget, ScalerFont};
use zeno::{Command, Fill, Format, Join, Mask, Point, Stroke};

/// Một font đã nạp.
#[derive(Clone)]
pub struct Font {
    model: skrifa::Font,
}

/// Khoảng trên và dưới đường chân chữ, tính bằng điểm ảnh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
}

impl Font {
    /// Nạp font từ dữ liệu. `index` chọn font trong file `.ttc` (file đơn thì là 0).
    pub fn from_bytes(data: Vec<u8>, index: u32) -> Option<Self> {
        skrifa::Font::new(data, index).map(|model| Self { model })
    }

    pub fn from_file(path: impl AsRef<Path>, index: u32) -> std::io::Result<Option<Self>> {
        Ok(Self::from_bytes(std::fs::read(path)?, index))
    }

    /// Bản của font biến thiên ở toạ độ cho trước, ví dụ `[("wght", 700.0)]`. Trục font không có
    /// thì bỏ qua; font không biến thiên thì trả về như cũ.
    pub fn with_variations(&self, variations: &[(&str, f32)]) -> Self {
        Self { model: self.model.instance_builder().variations(variations.iter().copied()).build() }
    }

    /// Font có glyph cho ký tự `ch`.
    pub fn has_char(&self, ch: char) -> bool {
        self.model.charmap().map_unicode(ch as u32).is_some()
    }

    /// Tìm một file font theo tên trong các thư mục font thường gặp của macOS và Linux (và trong
    /// `$TRE_FONT_DIR` nếu đặt, để thử font chưa cài).
    pub fn find(file_name: &str) -> Option<Self> {
        let mut dirs = Vec::new();
        if let Some(dir) = std::env::var_os("TRE_FONT_DIR") {
            dirs.push(std::path::PathBuf::from(dir));
        }
        if let Some(home) = std::env::var_os("HOME") {
            let home = std::path::PathBuf::from(home);
            for d in ["Library/Fonts", ".local/share/fonts", ".fonts"] {
                dirs.push(home.join(d));
            }
        }
        for d in ["/Library/Fonts", "/usr/share/fonts/TTF", "/usr/share/fonts/truetype", "/usr/share/fonts", "/usr/local/share/fonts"] {
            dirs.push(std::path::PathBuf::from(d));
        }
        dirs.iter().find_map(|d| Self::from_file(d.join(file_name), 0).ok().flatten())
    }

    /// Khoảng trên/dưới đường chân chữ ở cỡ `size`, lấy từ bảng OS/2 hoặc hhea của font.
    pub fn line_metrics(&self, size: f32) -> LineMetrics {
        let scaler = ScalerFont::unhinted(self.model.clone(), Some(size));
        let m = scaler.metrics();
        let line = if m.use_typo_metrics() { m.typo_line().or(m.h_line()) } else { m.h_line().or(m.typo_line()) };
        match line {
            Some(l) => LineMetrics { ascent: l.ascender, descent: l.descender.abs(), line_gap: l.line_gap },
            None => LineMetrics { ascent: size * 0.8, descent: size * 0.2, line_gap: 0.0 },
        }
    }
}

/// Mức hinting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hinting {
    /// Không nắn nét: giữ đúng hình dáng thiết kế, như macOS.
    None,
    /// Hinting nhẹ: chỉ nắn theo chiều dọc bằng bộ hinting tự động, như "hintslight" trên Linux.
    Light,
    /// Hinting đầy đủ: dùng chỉ dẫn trong font nếu có, nắn cả hai chiều, như Windows.
    Full,
}

/// Cách khử răng cưa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Antialias {
    /// Một độ phủ cho cả điểm ảnh.
    Gray,
    /// Ba độ phủ cho ba điểm con xếp ngang R, G, B từ trái sang (như ClearType, như Zed). Hợp màn
    /// thường (khoảng 100 điểm ảnh mỗi inch); màn Retina không cần.
    Lcd,
    /// Như [`Antialias::Lcd`], cho màn có điểm con xếp B, G, R từ trái sang.
    LcdBgr,
}

impl Antialias {
    /// Theo điểm con (ba độ phủ mỗi điểm ảnh).
    pub fn is_lcd(self) -> bool {
        !matches!(self, Antialias::Gray)
    }
}

/// Cách trộn màu chữ vào nền.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blend {
    /// Trộn thẳng trên giá trị sRGB. Chữ tối trên nền sáng trông mảnh, chữ sáng trên nền tối trông đậm.
    Srgb,
    /// Trộn trong không gian tuyến tính. Đúng vật lý, độ dày đồng đều giữa nền sáng và nền tối.
    Linear,
    /// Như Windows Terminal (DirectWrite) và Zed: trộn trên giá trị sRGB, nhưng trước đó chỉnh độ
    /// phủ theo `gamma` (1.0…2.2) và độ sáng của màu chữ, để nét chữ sáng trên nền tối đầy đặn
    /// mà không loang; chữ tối được tăng tương phản thêm `enhanced_contrast` (0 là không).
    /// [`Settings::contrast`] không dùng với cách trộn này.
    DirectWrite { gamma: f32, enhanced_contrast: f32 },
}

/// Toàn bộ thiết lập render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub hinting: Hinting,
    pub antialias: Antialias,
    /// Đặt glyph ở vị trí lẻ 1/4 điểm ảnh thay vì làm tròn, khoảng cách chữ đều hơn.
    pub subpixel_positioning: bool,
    /// Làm đậm nét, tính bằng điểm ảnh mỗi bên (giống "stem darkening" của macOS). 0 là tắt.
    pub darken: f32,
    pub blend: Blend,
    /// Nắn độ phủ trước khi trộn: 1.0 giữ nguyên, lớn hơn 1 làm nét đậm hơn. Chỉ dùng với
    /// [`Blend::Srgb`] và [`Blend::Linear`].
    pub contrast: f32,
}

/// Biến môi trường chọn cách khử răng cưa cho chữ giao diện (xem [`Settings::from_env`]).
pub const AA_ENV: &str = "TRE_TEXT_AA";
/// Biến môi trường đổi gamma của cách trộn DirectWrite (như `ZED_FONTS_GAMMA` của Zed).
pub const GAMMA_ENV: &str = "TRE_TEXT_GAMMA";
/// Biến môi trường đổi độ tăng tương phản của cách trộn DirectWrite (như
/// `ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST` / `ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST` của Zed).
pub const CONTRAST_ENV: &str = "TRE_TEXT_CONTRAST";

impl Settings {
    /// Như terminal của Zed trên Linux (Zed 1.31):
    /// - hinting bằng chỉ dẫn trong font, font không có thì bộ hinting tự động, nhắm màn LCD ngang
    ///   và giữ nguyên khoảng tiến của chữ (Zed: swash `hint(true)`, tức Skrifa
    ///   `HintingMode::Smooth { lcd_subpixel: Horizontal, preserve_linear_metrics: true }`);
    /// - điểm con RGB, mỗi kênh là độ phủ của nét dịch 0,3 px (zeno `Format::subpixel_bgra`);
    /// - vị trí lẻ 1/4 px theo chiều ngang, chiều dọc làm tròn (`SUBPIXEL_VARIANTS_X = 4`);
    /// - trộn kiểu DirectWrite, gamma 1.8, tăng tương phản 0.5 (mặc định của `ZED_FONTS_GAMMA`,
    ///   `ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST`);
    /// - không làm đậm nét.
    pub const ZED_LCD: Settings = Settings {
        hinting: Hinting::Full,
        antialias: Antialias::Lcd,
        subpixel_positioning: true,
        darken: 0.0,
        blend: Blend::DirectWrite { gamma: 1.8, enhanced_contrast: 0.5 },
        contrast: 1.0,
    };

    /// Như Zed khi không vẽ được theo điểm con (cửa sổ trong suốt, GPU thiếu dual-source
    /// blending): khử răng cưa xám, tăng tương phản 1.0 (`ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST`).
    pub const ZED_GRAY: Settings = Settings {
        antialias: Antialias::Gray,
        blend: Blend::DirectWrite { gamma: 1.8, enhanced_contrast: 1.0 },
        ..Self::ZED_LCD
    };

    /// Kiểu mặc định cũ của distro (tới bản 0.26): hinting nhẹ, khử răng cưa xám, vị trí lẻ
    /// 1/4 px, trộn tuyến tính, làm đậm 0.08 px, tương phản 1.15.
    pub const CLASSIC: Settings = Settings {
        hinting: Hinting::Light,
        antialias: Antialias::Gray,
        subpixel_positioning: true,
        darken: 0.08,
        blend: Blend::Linear,
        contrast: 1.15,
    };

    /// Kiểu mặc định của distro: như terminal của Zed.
    pub const RECOMMENDED: Settings = Self::ZED_LCD;

    /// Thiết lập cho chữ giao diện: [`Settings::RECOMMENDED`], đổi được bằng biến môi trường:
    /// - `TRE_TEXT_AA`: `rgb` (mặc định), `bgr` (màn có điểm con xếp B, G, R), `gray` (khử răng
    ///   cưa xám như Zed), `classic` (kiểu cũ, [`Settings::CLASSIC`]). Compositor tự đặt `bgr`
    ///   hoặc `gray` theo màn hình nếu biến chưa có (xem `domain::text_aa` của compositor);
    /// - `TRE_TEXT_GAMMA` (1.0…2.2, mặc định 1.8) và `TRE_TEXT_CONTRAST` (từ 0, mặc định 0.5 với
    ///   điểm con, 1.0 với xám) chỉnh cách trộn DirectWrite.
    pub fn from_env() -> Settings {
        let var = |name| std::env::var(name).ok();
        Self::parse(var(AA_ENV).as_deref(), var(GAMMA_ENV).as_deref(), var(CONTRAST_ENV).as_deref())
    }

    /// Phần đọc giá trị của [`Settings::from_env`]. Giá trị không hiểu thì bỏ qua.
    pub fn parse(aa: Option<&str>, gamma: Option<&str>, contrast: Option<&str>) -> Settings {
        let mut s = match aa.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("gray" | "grey" | "grayscale") => Self::ZED_GRAY,
            Some("bgr") => Settings { antialias: Antialias::LcdBgr, ..Self::ZED_LCD },
            Some("classic") => Self::CLASSIC,
            _ => Self::ZED_LCD,
        };
        if let Blend::DirectWrite { gamma: g, enhanced_contrast: k } = &mut s.blend {
            if let Some(v) = gamma.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()) {
                *g = v.clamp(1.0, 2.2);
            }
            if let Some(v) = contrast.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()) {
                *k = v.max(0.0);
            }
        }
        s
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::RECOMMENDED
    }
}

/// Màu sRGB 8 bit.
pub type Rgb = [u8; 3];

// ---------------------------------------------------------------------------
// Font giao diện của distro
// ---------------------------------------------------------------------------

/// Chữ giao diện đậm hơn độ đậm ghi trong code chừng này (400 thường thành 430): Google Sans ở
/// 400 trông mảnh trên nền tối. Trục `wght` của font tự giới hạn, nên 700 + 30 vẫn là 700.
pub const UI_WEIGHT_BOOST: f32 = 30.0;

/// File font chữ giao diện: Google Sans biến thiên (giấy phép OFL, gói của distro cài kèm).
pub const UI_FONT_FILE: &str = "GoogleSans[GRAD,opsz,wght].ttf";
/// File font biểu tượng của giao diện: Lucide (giấy phép ISC, gói của distro cài kèm). Biểu tượng
/// nằm ở vùng ký tự riêng U+E038…U+E856, tên và mã xem `font/codepoints.json` của gói `lucide-static`.
pub const LUCIDE_FONT_FILE: &str = "lucide.ttf";
/// File font Nerd Font: font dự phòng cho biểu tượng chưa có trong Lucide.
pub const ICON_FONT_FILE: &str = "RobotoMonoNerdFontPropo-Regular.ttf";

/// Các font biểu tượng tìm thấy trên máy.
#[derive(Clone, Default)]
pub struct IconFonts {
    lucide: Option<Font>,
    nerd: Option<Font>,
}

impl IconFonts {
    pub fn find() -> Self {
        Self { lucide: Font::find(LUCIDE_FONT_FILE), nerd: Font::find(ICON_FONT_FILE) }
    }

    /// Thêm Lucide và Nerd Font (nếu `r` chưa có sẵn biểu tượng Nerd Font) làm font dự phòng của `r`.
    pub fn attach(&self, mut r: Renderer) -> Renderer {
        if let Some(lucide) = &self.lucide {
            r = r.with_icon_font(lucide.clone());
        }
        if let Some(nerd) = &self.nerd
            && !r.font().has_char('\u{f028}')
        {
            r = r.with_fallback(nerd.clone());
        }
        r
    }
}

/// Font giao diện đã tìm thấy: Google Sans cho chữ, Lucide (và RobotoMono Nerd Font Propo) cho biểu
/// tượng.
pub struct UiFonts {
    sans: Font,
    icons: IconFonts,
}

impl UiFonts {
    /// Tìm Google Sans (và font biểu tượng); máy chưa có Google Sans thì `None`.
    pub fn find() -> Option<Self> {
        Some(Self { sans: Font::find(UI_FONT_FILE)?, icons: IconFonts::find() })
    }

    /// Bộ render chữ giao diện ở độ đậm `weight` (400 thường … 700 đậm), bản Text của Google Sans
    /// (opsz 17), biểu tượng lấy từ font biểu tượng.
    pub fn renderer(&self, weight: f32, settings: Settings) -> Renderer {
        let weight = weight + UI_WEIGHT_BOOST;
        self.icons.attach(Renderer::new(self.sans.with_variations(&[("wght", weight), ("opsz", 17.0)]), settings))
    }
}

// ---------------------------------------------------------------------------
// Renderer có bộ nhớ đệm
// ---------------------------------------------------------------------------

/// (font trong danh sách của `Renderer`, glyph, cỡ chữ, phần lẻ vị trí × 4).
type GlyphKey = (u8, u32, u32, u8);

/// Một glyph đã tô, kèm khoảng tiến đã nắn (nếu hinting có đổi).
struct GlyphOut {
    mask: Option<GlyphMask>,
    hinted_advance: Option<f32>,
}

/// Một glyph đã đặt chỗ trên dòng.
struct Placed {
    x: i32,
    y: i32,
    key: GlyphKey,
}

/// Bộ render cho một font (kèm các font dự phòng) và một bộ thiết lập, có bộ nhớ đệm nét theo cỡ
/// chữ và glyph đã tô. Giao diện vẽ lại liên tục nên cần giữ một `Renderer` lâu dài thay vì tạo mới
/// mỗi lần.
pub struct Renderer {
    /// Font chính trước, rồi các font dự phòng.
    slots: Vec<Slot>,
    settings: Settings,
    glyphs: HashMap<GlyphKey, GlyphOut>,
}

/// Một font trong `Renderer`, với bộ dựng nét theo từng cỡ chữ.
struct Slot {
    font: Font,
    upem: f32,
    /// Hạ glyph xuống chừng này (tính theo cỡ chữ, 1.0 là một cỡ chữ) so với đường chân chữ.
    drop: f32,
    scalers: HashMap<u32, ScalerFont>,
}

impl Slot {
    fn new(font: Font) -> Self {
        let upem = font.model.units_per_em() as f32;
        Self { font, upem, drop: 0.0, scalers: HashMap::new() }
    }
}

/// Ký tự vùng dùng riêng (Private Use Area): mỗi font gán một nghĩa khác nhau.
fn private_use(ch: char) -> bool {
    matches!(ch as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// Ảnh độ phủ của một hoặc nhiều dòng chữ, chưa tô màu.
#[derive(Clone, Debug, PartialEq)]
pub struct Coverage {
    pub width: u32,
    pub height: u32,
    /// Góc trên trái của ảnh so với góc trên trái hộp dòng đầu tiên. Thường âm vài điểm ảnh
    /// vì glyph và dấu có thể tràn ra ngoài hộp dòng.
    pub origin_x: i32,
    pub origin_y: i32,
    /// Độ phủ 0..255, theo hàng.
    pub data: Vec<u8>,
}

impl Coverage {
    /// Đổi sang RGBA (alpha thường, không nhân sẵn) với một màu chữ.
    pub fn to_rgba(&self, color: Rgb, alpha: f32) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.data.len() * 4);
        for &a in &self.data {
            out.extend_from_slice(&color);
            out.push((a as f32 * alpha).round() as u8);
        }
        out
    }
}

impl Renderer {
    pub fn new(font: Font, settings: Settings) -> Self {
        Self { slots: vec![Slot::new(font)], settings, glyphs: HashMap::new() }
    }

    /// Thêm font dự phòng: ký tự các font trước không có thì lấy từ font này.
    pub fn with_fallback(mut self, font: Font) -> Self {
        self.slots.push(Slot::new(font));
        self
    }

    /// Thêm font biểu tượng kiểu Lucide làm font dự phòng: mỗi glyph là một ô vuông một cỡ chữ đặt
    /// trên đường chân chữ, nên được hạ xuống để tâm ô trùng tâm dòng chữ của font chính (cùng tâm
    /// mà [`Font::line_metrics`] dùng để căn chữ giữa theo chiều dọc).
    pub fn with_icon_font(mut self, font: Font) -> Self {
        let lm = self.font().line_metrics(1.0);
        let mut slot = Slot::new(font);
        slot.drop = 0.5 - (lm.ascent - lm.descent) / 2.0;
        self.slots.push(slot);
        self
    }

    /// Font chính (dùng cho số đo dòng: chân chữ, chiều cao).
    pub fn font(&self) -> &Font {
        &self.slots[0].font
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// Xoá bộ nhớ đệm (ví dụ khi đổi tỉ lệ màn hình và các cỡ cũ không dùng nữa).
    pub fn clear_cache(&mut self) {
        self.slots.iter_mut().for_each(|s| s.scalers.clear());
        self.glyphs.clear();
    }

    fn glyph(&mut self, slot: usize, size: f32, glyph: u32, frac: f32) -> &GlyphOut {
        let Renderer { slots, settings, glyphs } = self;
        let size_key = size.to_bits();
        let key = (slot as u8, glyph, size_key, (frac * 4.0).round() as u8);
        glyphs.entry(key).or_insert_with(|| {
            let Slot { font, scalers, .. } = &mut slots[slot];
            let scaler = scalers.entry(size_key).or_insert_with(|| make_scaler(font, size, settings));
            raster_glyph(scaler, glyph, frac, settings)
        })
    }

    /// Chia dòng thành các đoạn liền nhau cùng một font: mỗi ký tự lấy font đầu tiên có nó (font
    /// chính được ưu tiên, nên chữ số sau một biểu tượng vẫn về font chính); không font nào có thì
    /// font chính. Riêng ký tự vùng dùng riêng (biểu tượng) thì font dự phòng trước: font chữ có ký
    /// tự ở vùng đó (như các Nerd Font) gán cho nó một hình khác. Khoảng trắng đi theo đoạn đang có.
    fn runs<'t>(&self, text: &'t str) -> Vec<(usize, &'t str)> {
        if self.slots.len() == 1 {
            return vec![(0, text)];
        }
        let maps: Vec<_> = self.slots.iter().map(|s| s.font.model.charmap()).collect();
        let has = |slot: usize, ch: char| maps[slot].map_unicode(ch as u32).is_some();
        let mut runs = Vec::new();
        let mut cur: Option<(usize, usize)> = None; // (font, byte bắt đầu)
        for (i, ch) in text.char_indices() {
            if cur.is_some() && (ch.is_whitespace() || ch.is_control()) {
                continue;
            }
            let n = self.slots.len();
            let slot = if private_use(ch) { (1..n).chain([0]).find(|&k| has(k, ch)) } else { (0..n).find(|&k| has(k, ch)) };
            let slot = slot.unwrap_or(0);
            match cur {
                Some((cs, _)) if cs == slot => {}
                Some((cs, start)) => {
                    runs.push((cs, &text[start..i]));
                    cur = Some((slot, i));
                }
                None => cur = Some((slot, i)),
            }
        }
        if let Some((slot, start)) = cur {
            runs.push((slot, &text[start..]));
        }
        runs
    }

    /// Đặt các glyph của một dòng bắt đầu từ `x`, chân chữ tại `baseline`. Trả về bề rộng dòng.
    fn place_line(&mut self, text: &str, size: f32, x: f32, baseline: f32, out: &mut Vec<Placed>) -> f32 {
        let mut pen = x;
        for (slot, run) in self.runs(text) {
            pen = self.place_run(slot, run, size, pen, baseline, out);
        }
        pen - x
    }

    /// Đặt một đoạn chữ cùng font `slot` từ `pen`; trả về vị trí bút sau đoạn.
    fn place_run(&mut self, slot: usize, text: &str, size: f32, mut pen: f32, baseline: f32, out: &mut Vec<Placed>) -> f32 {
        let s = self.settings;
        let scale = size / self.slots[slot].upem;
        let drop = self.slots[slot].drop * size;
        for g in shape(&self.slots[slot].font, text) {
            let gx = pen + g.x_offset * scale;
            let gy = baseline + drop - g.y_offset * scale;
            let (ix, frac) = if s.subpixel_positioning {
                let fx = gx.floor();
                (fx, ((gx - fx) * 4.0).round() / 4.0)
            } else {
                (gx.round(), 0.0)
            };
            // frac = 1.0 nghĩa là sang hẳn điểm ảnh kế tiếp.
            let (ix, frac) = if frac >= 1.0 { (ix + 1.0, 0.0) } else { (ix, frac) };
            let out_glyph = self.glyph(slot, size, g.glyph, frac);
            let hinted = out_glyph.hinted_advance;
            if out_glyph.mask.is_some() {
                out.push(Placed { x: ix as i32, y: gy.round() as i32, key: (slot as u8, g.glyph, size.to_bits(), (frac * 4.0) as u8) });
            }
            let adv = g.x_advance * scale;
            pen += match (s.subpixel_positioning, s.hinting) {
                (true, _) => adv,
                // Hinting đầy đủ nắn cả chiều ngang nên glyph rộng ra; dùng khoảng tiến đã nắn
                // như FreeType, nếu không chữ sẽ đè lên nhau.
                (false, Hinting::Full) => hinted.unwrap_or(adv).round(),
                (false, _) => adv.round(),
            };
        }
        pen
    }

    /// Bề rộng một dòng chữ ở cỡ `size`, tính bằng điểm ảnh.
    pub fn measure(&mut self, text: &str, size: f32) -> f32 {
        let mut sink = Vec::new();
        self.place_line(text, size, 0.0, 0.0, &mut sink)
    }

    /// Ngắt chữ thành các dòng không rộng quá `max_width`. Giữ nguyên các dòng có sẵn (`\n`);
    /// từ dài hơn cả dòng thì ngắt giữa từ.
    pub fn wrap(&mut self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let space = self.measure(" ", size);
        let mut lines = Vec::new();
        for para in text.split('\n') {
            let mut line = String::new();
            let mut width = 0.0;
            for word in para.split(' ').filter(|w| !w.is_empty()) {
                let w = self.measure(word, size);
                if !line.is_empty() && width + space + w > max_width {
                    lines.push(std::mem::take(&mut line));
                    width = 0.0;
                }
                if line.is_empty() && w > max_width {
                    // Từ quá dài: ngắt theo ký tự.
                    for ch in word.chars() {
                        let cw = self.measure(ch.encode_utf8(&mut [0; 4]), size);
                        if !line.is_empty() && width + cw > max_width {
                            lines.push(std::mem::take(&mut line));
                            width = 0.0;
                        }
                        line.push(ch);
                        width += cw;
                    }
                    continue;
                }
                if !line.is_empty() {
                    line.push(' ');
                    width += space;
                }
                line.push_str(word);
                width += w;
            }
            lines.push(line);
        }
        lines
    }

    /// Render các dòng chữ thành ảnh độ phủ. `line_height` là khoảng cách giữa hai chân chữ.
    /// Khử răng cưa luôn là xám ở đây (ảnh độ phủ chỉ có một kênh).
    pub fn render_lines(&mut self, lines: &[String], size: f32, line_height: f32) -> Coverage {
        let lm = self.font().line_metrics(size);
        let half_leading = ((line_height - (lm.ascent + lm.descent)) / 2.0).max(0.0);
        let mut placed = Vec::new();
        let mut max_w: f32 = 0.0;
        for (i, line) in lines.iter().enumerate() {
            let baseline = (i as f32 * line_height + half_leading + lm.ascent).round();
            max_w = max_w.max(self.place_line(line, size, 0.0, baseline, &mut placed));
        }
        let (mut x0, mut y0) = (0i32, 0i32);
        let (mut x1, mut y1) = (max_w.ceil() as i32, (line_height * lines.len() as f32).ceil() as i32);
        for p in &placed {
            if let Some(m) = self.glyphs.get(&p.key).and_then(|g| g.mask.as_ref()) {
                x0 = x0.min(p.x + m.left);
                y0 = y0.min(p.y + m.top);
                x1 = x1.max(p.x + m.left + m.width as i32);
                y1 = y1.max(p.y + m.top + m.height as i32);
            }
        }
        let (width, height) = ((x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
        let mut acc = vec![0f32; (width * height) as usize];
        for p in &placed {
            let Some(m) = self.glyphs.get(&p.key).and_then(|g| g.mask.as_ref()) else { continue };
            for my in 0..m.height {
                let y = (p.y + m.top + my as i32 - y0) as u32;
                for mx in 0..m.width {
                    let c = m.coverage(mx, my);
                    let a = if m.rgb { (c[0] + c[1] + c[2]) / 3.0 } else { c[0] };
                    if a > 0.0 {
                        let x = (p.x + m.left + mx as i32 - x0) as u32;
                        let d = &mut acc[(y * width + x) as usize];
                        *d += a * (1.0 - *d); // chồng hai glyph như hai lớp mờ
                    }
                }
            }
        }
        let contrast = self.settings.contrast;
        let data = acc.into_iter().map(|a| (shape_coverage(a, contrast) * 255.0).round() as u8).collect();
        Coverage { width, height, origin_x: x0, origin_y: y0, data }
    }
}

fn make_scaler(font: &Font, size: f32, s: &Settings) -> ScalerFont {
    match s.hinting {
        Hinting::None => ScalerFont::unhinted(font.model.clone(), Some(size)),
        Hinting::Light => {
            ScalerFont::hinted(font.model.clone(), size, HintOptions::auto().with_target(RasterTarget::Light))
        }
        // Với điểm con và vị trí lẻ, đây đúng là cách Zed nắn nét. Vị trí lẻ thì chữ đặt theo khoảng
        // tiến chưa nắn, nên hinting cũng không được kéo rộng glyph (preserve_linear_metrics).
        Hinting::Full => ScalerFont::hinted(
            font.model.clone(),
            size,
            HintOptions::auto_fallback()
                .with_target(if s.antialias.is_lcd() { RasterTarget::Lcd } else { RasterTarget::Normal })
                .with_preserve_linear_metrics(s.subpixel_positioning),
        ),
    }
}

fn raster_glyph(scaler: &ScalerFont, glyph: u32, frac: f32, s: &Settings) -> GlyphOut {
    let mut out = GlyphOut { mask: None, hinted_advance: None };
    if let Some(outline) = scaler.outline(GlyphId::new(glyph)) {
        let mut sink = Sink { cmds: Vec::new(), dx: frac };
        if let Ok(drawn) = outline.draw(DrawMemory::Scratch, &mut sink) {
            out.hinted_advance = drawn.h_advance;
            out.mask = rasterize(&sink.cmds, s.darken, s.antialias);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Canvas: ảnh có nền, cho font-lab
// ---------------------------------------------------------------------------

/// Ảnh RGB để vẽ chữ lên.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Từng điểm ảnh, 3 byte R G B, theo hàng.
    pub pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, bg: Rgb) -> Self {
        let pixels = bg.iter().copied().cycle().take(width as usize * height as usize * 3).collect();
        Self { width, height, pixels }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: Rgb) {
        for yy in y.max(0)..(y + h as i32).min(self.height as i32) {
            for xx in x.max(0)..(x + w as i32).min(self.width as i32) {
                let i = (yy as usize * self.width as usize + xx as usize) * 3;
                self.pixels[i..i + 3].copy_from_slice(&color);
            }
        }
    }

    /// Lấy một vùng ảnh.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Canvas {
        let mut out = Canvas::new(w, h, [0, 0, 0]);
        for yy in 0..h.min(self.height.saturating_sub(y)) {
            for xx in 0..w.min(self.width.saturating_sub(x)) {
                let src = (((y + yy) * self.width + x + xx) * 3) as usize;
                let dst = ((yy * w + xx) * 3) as usize;
                out.pixels[dst..dst + 3].copy_from_slice(&self.pixels[src..src + 3]);
            }
        }
        out
    }

    /// Phóng to bằng cách nhân điểm ảnh (không làm mịn), để soi từng điểm ảnh.
    pub fn zoom(&self, factor: u32) -> Canvas {
        let mut out = Canvas::new(self.width * factor, self.height * factor, [0, 0, 0]);
        for y in 0..out.height {
            for x in 0..out.width {
                let src = (((y / factor) * self.width + x / factor) * 3) as usize;
                let dst = ((y * out.width + x) * 3) as usize;
                out.pixels[dst..dst + 3].copy_from_slice(&self.pixels[src..src + 3]);
            }
        }
        out
    }

    /// Dán một ảnh khác vào vị trí (x, y).
    pub fn blit(&mut self, src: &Canvas, x: i32, y: i32) {
        for sy in 0..src.height as i32 {
            for sx in 0..src.width as i32 {
                let (dx, dy) = (x + sx, y + sy);
                if dx < 0 || dy < 0 || dx >= self.width as i32 || dy >= self.height as i32 {
                    continue;
                }
                let s = ((sy as u32 * src.width + sx as u32) * 3) as usize;
                let d = ((dy as u32 * self.width + dx as u32) * 3) as usize;
                self.pixels[d..d + 3].copy_from_slice(&src.pixels[s..s + 3]);
            }
        }
    }

    /// Vẽ một dòng chữ, đường chân chữ tại `baseline`. Trả về bề rộng đã vẽ.
    pub fn draw_text(
        &mut self,
        font: &Font,
        text: &str,
        size: f32,
        x: f32,
        baseline: f32,
        color: Rgb,
        s: &Settings,
    ) -> f32 {
        let mut r = Renderer::new(font.clone(), *s);
        self.draw_text_with(&mut r, text, size, x, baseline, color)
    }

    /// Như [`Canvas::draw_text`] nhưng dùng một `Renderer` có sẵn (giữ bộ nhớ đệm giữa các lần vẽ).
    pub fn draw_text_with(&mut self, r: &mut Renderer, text: &str, size: f32, x: f32, baseline: f32, color: Rgb) -> f32 {
        let mut placed = Vec::new();
        let width = r.place_line(text, size, x, baseline, &mut placed);
        let s = r.settings;
        for p in placed {
            if let Some(mask) = r.glyphs.get(&p.key).and_then(|g| g.mask.as_ref()) {
                self.composite(p.x + mask.left, p.y + mask.top, mask, color, &s);
            }
        }
        width
    }

    /// Tô hình chữ nhật bo góc, khử răng cưa ở mép, trộn màu tuyến tính.
    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgb) {
        let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
        let fg = color.map(to_linear);
        let (cx, cy, hw, hh) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
        let x0 = x.floor().max(0.0) as i32;
        let y0 = y.floor().max(0.0) as i32;
        let x1 = (x + w).ceil().min(self.width as f32) as i32;
        let y1 = (y + h).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                // Khoảng cách có dấu từ tâm điểm ảnh tới hình (âm là bên trong).
                let qx = (px as f32 + 0.5 - cx).abs() - (hw - r);
                let qy = (py as f32 + 0.5 - cy).abs() - (hh - r);
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                let a = (0.5 - d).clamp(0.0, 1.0);
                if a <= 0.0 {
                    continue;
                }
                let i = (py as usize * self.width as usize + px as usize) * 3;
                for c in 0..3 {
                    let b = to_linear(self.pixels[i + c]);
                    self.pixels[i + c] = from_linear(b + (fg[c] - b) * a);
                }
            }
        }
    }

    fn composite(&mut self, left: i32, top: i32, mask: &GlyphMask, color: Rgb, s: &Settings) {
        if let Blend::DirectWrite { gamma, enhanced_contrast } = s.blend {
            self.composite_directwrite(left, top, mask, &AlphaFix::new(color, gamma, enhanced_contrast));
            return;
        }
        let fg_lin = color.map(to_linear);
        for my in 0..mask.height as i32 {
            let y = top + my;
            if y < 0 || y >= self.height as i32 {
                continue;
            }
            for mx in 0..mask.width as i32 {
                let x = left + mx;
                if x < 0 || x >= self.width as i32 {
                    continue;
                }
                let cov = mask.coverage(mx as u32, my as u32);
                if cov == [0.0; 3] {
                    continue;
                }
                let i = (y as usize * self.width as usize + x as usize) * 3;
                for c in 0..3 {
                    let a = shape_coverage(cov[c], s.contrast);
                    let bg = self.pixels[i + c];
                    self.pixels[i + c] = match s.blend {
                        Blend::Srgb => (bg as f32 + (color[c] as f32 - bg as f32) * a).round().clamp(0.0, 255.0) as u8,
                        Blend::Linear => {
                            let b = to_linear(bg);
                            from_linear(b + (fg_lin[c] - b) * a)
                        }
                        Blend::DirectWrite { .. } => unreachable!("trộn ở composite_directwrite"),
                    };
                }
            }
        }
    }

    /// Trộn kiểu DirectWrite, làm đúng như shader của Zed (`fs_subpixel_sprite`, `fs_mono_sprite`)
    /// cộng phép trộn của GPU trên khung hình 8 bit không phải sRGB: độ phủ được tăng tương phản
    /// (chỉ với chữ tối), chỉnh theo gamma và độ sáng màu chữ, rồi trộn thẳng trên giá trị sRGB:
    /// `nền + (chữ − nền) × độ phủ`, mỗi kênh một độ phủ nếu tô theo điểm con.
    fn composite_directwrite(&mut self, left: i32, top: i32, mask: &GlyphMask, fix: &AlphaFix) {
        let fg = fix.fg;
        for my in 0..mask.height as i32 {
            let y = top + my;
            if y < 0 || y >= self.height as i32 {
                continue;
            }
            for mx in 0..mask.width as i32 {
                let x = left + mx;
                if x < 0 || x >= self.width as i32 {
                    continue;
                }
                let cov = mask.coverage(mx as u32, my as u32);
                if cov == [0.0; 3] {
                    continue;
                }
                let a = if mask.rgb { fix.subpixel(cov) } else { [fix.gray(cov[0]); 3] };
                let i = (y as usize * self.width as usize + x as usize) * 3;
                for c in 0..3 {
                    let bg = self.pixels[i + c] as f32 / 255.0;
                    self.pixels[i + c] = ((fg[c] * a[c] + bg * (1.0 - a[c])) * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Chỉnh độ phủ trước khi trộn trên sRGB, như DirectWrite. Chép từ Windows Terminal
/// (`src/renderer/atlas/dwrite.hlsl` và `dwrite.cpp`, Copyright (c) Microsoft Corporation, giấy phép
/// MIT), qua Zed (`shaders.wgsl`, `get_gamma_correction_ratios`).
struct AlphaFix {
    /// Hệ số chỉnh theo gamma (4 số của bảng dưới, đã chuẩn hoá).
    g: [f32; 4],
    /// Màu chữ, giá trị sRGB 0..1.
    fg: [f32; 3],
    /// Độ sáng cảm nhận của màu chữ (hệ số Rec. 601).
    brightness: f32,
    /// Độ tăng tương phản thật: đủ với chữ tối, giảm dần về 0 khi chữ sáng dần.
    contrast: f32,
}

impl AlphaFix {
    fn new(color: Rgb, gamma: f32, enhanced_contrast: f32) -> Self {
        let fg = color.map(|c| c as f32 / 255.0);
        let brightness = fg[0] * 0.30 + fg[1] * 0.59 + fg[2] * 0.11;
        // light_on_dark_contrast của Windows Terminal: chữ sáng (độ sáng ≥ 0.75) không tăng.
        let contrast = enhanced_contrast * (4.0 * (0.75 - brightness)).clamp(0.0, 1.0);
        Self { g: gamma_ratios(gamma), fg, brightness, contrast }
    }

    fn enhance(&self, a: f32) -> f32 {
        let k = self.contrast;
        a * (k + 1.0) / (a * k + 1.0)
    }

    fn correct(&self, a: f32, brightness: f32) -> f32 {
        let g = self.g;
        let adjust = g[0] * brightness + g[1];
        let correction = adjust * a + (g[2] * brightness + g[3]);
        (a + a * (1.0 - a) * correction).clamp(0.0, 1.0)
    }

    /// Khử răng cưa xám: một độ phủ, chỉnh theo độ sáng chung của màu chữ.
    fn gray(&self, a: f32) -> f32 {
        self.correct(self.enhance(a), self.brightness)
    }

    /// Theo điểm con: mỗi kênh chỉnh theo độ sáng của chính kênh đó trong màu chữ.
    fn subpixel(&self, a: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|c| self.correct(self.enhance(a[c]), self.fg[c]))
    }
}

/// Bốn hệ số chỉnh độ phủ ứng với `gamma` (1.0…2.2, làm tròn tới 0.1), từ bảng
/// `GAMMA_INCORRECT_TARGET_RATIOS` của Windows Terminal (giấy phép MIT, xem [`AlphaFix`]).
fn gamma_ratios(gamma: f32) -> [f32; 4] {
    const TABLE: [[f32; 4]; 13] = [
        [0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0], // gamma = 1.0
        [0.0166 / 4.0, -0.0807 / 4.0, 0.2227 / 4.0, -0.0751 / 4.0], // gamma = 1.1
        [0.0350 / 4.0, -0.1760 / 4.0, 0.4325 / 4.0, -0.1370 / 4.0], // gamma = 1.2
        [0.0543 / 4.0, -0.2821 / 4.0, 0.6302 / 4.0, -0.1876 / 4.0], // gamma = 1.3
        [0.0739 / 4.0, -0.3963 / 4.0, 0.8167 / 4.0, -0.2287 / 4.0], // gamma = 1.4
        [0.0933 / 4.0, -0.5161 / 4.0, 0.9926 / 4.0, -0.2616 / 4.0], // gamma = 1.5
        [0.1121 / 4.0, -0.6395 / 4.0, 1.1588 / 4.0, -0.2877 / 4.0], // gamma = 1.6
        [0.1300 / 4.0, -0.7649 / 4.0, 1.3159 / 4.0, -0.3080 / 4.0], // gamma = 1.7
        [0.1469 / 4.0, -0.8911 / 4.0, 1.4644 / 4.0, -0.3234 / 4.0], // gamma = 1.8
        [0.1627 / 4.0, -1.0170 / 4.0, 1.6051 / 4.0, -0.3347 / 4.0], // gamma = 1.9
        [0.1773 / 4.0, -1.1420 / 4.0, 1.7385 / 4.0, -0.3426 / 4.0], // gamma = 2.0
        [0.1908 / 4.0, -1.2652 / 4.0, 1.8650 / 4.0, -0.3476 / 4.0], // gamma = 2.1
        [0.2031 / 4.0, -1.3864 / 4.0, 1.9851 / 4.0, -0.3501 / 4.0], // gamma = 2.2
    ];
    const NORM13: f32 = ((0x10000 as f64) / (255.0 * 255.0) * 4.0) as f32;
    const NORM24: f32 = ((0x100 as f64) / 255.0 * 4.0) as f32;
    let index = ((gamma.clamp(1.0, 2.2) * 10.0).round() as usize).clamp(10, 22) - 10;
    let r = TABLE[index];
    [r[0] * NORM13, r[1] * NORM24, r[2] * NORM13, r[3] * NORM24]
}

// ---------------------------------------------------------------------------
// Ghép chữ, dựng nét, tô điểm ảnh
// ---------------------------------------------------------------------------

/// Một glyph sau khi ghép chữ, đơn vị là đơn vị thiết kế của font.
#[derive(Clone, Copy, Debug)]
struct Shaped {
    glyph: u32,
    x_advance: f32,
    x_offset: f32,
    y_offset: f32,
}

fn shape(font: &Font, text: &str) -> Vec<Shaped> {
    let shaper = ShaperFont::new(&font.model);
    let mut buffer = Buffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    if harfrust::shape(&shaper, &mut buffer, ShapeOptions::new()).is_err() {
        return Vec::new();
    }
    buffer
        .glyph_infos()
        .iter()
        .zip(buffer.glyph_positions())
        .map(|(info, pos)| Shaped {
            glyph: info.glyph_id,
            x_advance: pos.x_advance as f32,
            x_offset: pos.x_offset as f32,
            y_offset: pos.y_offset as f32,
        })
        .collect()
}

/// Nhận nét từ Skrifa, đổi sang lệnh vẽ của zeno. Lật trục y (font: y lên, ảnh: y xuống)
/// và dịch theo phần lẻ của vị trí.
struct Sink {
    cmds: Vec<Command>,
    dx: f32,
}

impl Sink {
    fn p(&self, x: f32, y: f32) -> Point {
        Point::new(x + self.dx, -y)
    }
}

impl PathSink for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.cmds.push(Command::MoveTo(p));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.cmds.push(Command::LineTo(p));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p) = (self.p(cx0, cy0), self.p(x, y));
        self.cmds.push(Command::QuadTo(c, p));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.p(cx0, cy0), self.p(cx1, cy1), self.p(x, y));
        self.cmds.push(Command::CurveTo(c0, c1, p));
    }
    fn close(&mut self) {
        self.cmds.push(Command::Close);
    }
}

/// Độ phủ của một glyph đã tô. `rgb` = true nghĩa là mỗi điểm ảnh có 3 độ phủ R, G, B.
#[derive(Clone, Debug)]
struct GlyphMask {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    rgb: bool,
    data: Vec<u8>,
}

impl GlyphMask {
    fn coverage(&self, x: u32, y: u32) -> [f32; 3] {
        let i = (y * self.width + x) as usize;
        if self.rgb {
            let p = &self.data[i * 3..i * 3 + 3];
            [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]
        } else {
            [self.data[i] as f32 / 255.0; 3]
        }
    }
}

/// Độ dịch của nét cho ba kênh R, G, B khi tô theo điểm con, như Zed (zeno
/// `Format::subpixel_bgra()`). zeno dịch nét theo từng số rồi tính độ phủ của cả điểm ảnh: nét dịch
/// sang phải 0,3 px thì điểm ảnh "nhìn" phần bên trái của nó, chỗ điểm con đỏ nằm. (`Format::Subpixel`
/// của zeno dùng [-0.3, 0, 0.3], tức đảo đỏ với xanh; Zed ghi chú lỗi này của swash và tự đổi lại.)
const SUBPIXEL_SHIFTS: [f32; 3] = [0.3, 0.0, -0.3];

fn rasterize(cmds: &[Command], darken: f32, aa: Antialias) -> Option<GlyphMask> {
    let pts = cmds.iter().flat_map(|c| match *c {
        Command::MoveTo(p) | Command::LineTo(p) => vec![p],
        Command::QuadTo(a, b) => vec![a, b],
        Command::CurveTo(a, b, c) => vec![a, b, c],
        Command::Close => vec![],
    });
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    if x0 > x1 || y0 > y1 {
        return None; // glyph rỗng, ví dụ dấu cách
    }
    let pad = darken.ceil() as i32 + 2;
    // Theo điểm con thì ảnh rộng đúng bằng khung nét làm tròn ra điểm ảnh, như zeno tự tính khi
    // swash tô cho Zed: phần kênh đỏ/xanh dịch 0,3 px ra ngoài khung bị cắt, nên mép nét trùng lưới
    // điểm ảnh (sau hinting) không có viền màu, chữ sắc hơn. Khử răng cưa xám thì lề không đổi gì.
    let pad_x = if aa.is_lcd() { darken.ceil() as i32 } else { pad };
    let left = x0.floor() as i32 - pad_x;
    let top = y0.floor() as i32 - pad;
    let width = (x1.ceil() as i32 + pad_x - left) as u32;
    let height = (y1.ceil() as i32 + pad - top) as u32;
    let local: Vec<Command> = cmds.iter().map(|c| translate(*c, -left as f32, -top as f32)).collect();

    let format = if aa.is_lcd() { Format::CustomSubpixel(SUBPIXEL_SHIFTS) } else { Format::Alpha };
    let render = |stroke: Option<f32>| {
        let mut buf = vec![0u8; format.buffer_size(width, height)];
        let mut mask = Mask::new(&local);
        mask.size(width, height).format(format);
        match stroke {
            Some(w) => {
                let mut st = Stroke::new(w);
                st.join(Join::Round);
                mask.style(st);
            }
            None => {
                mask.style(Fill::NonZero);
            }
        }
        mask.render_into(&mut buf, None);
        buf
    };
    let mut cover = render(None);
    if darken > 0.0 {
        // Làm đậm: tô thêm viền rộng 2×darken quanh nét (mỗi bên darken), lấy độ phủ lớn hơn.
        let outline = render(Some(darken * 2.0));
        cover.iter_mut().zip(outline).for_each(|(a, b)| *a = (*a).max(b));
    }

    if !aa.is_lcd() {
        return Some(GlyphMask { left, top, width, height, rgb: false, data: cover });
    }
    // zeno ghi 4 byte mỗi điểm ảnh: độ phủ ở phần trái, giữa, phải của điểm ảnh, và một byte bỏ
    // trống. Màn RGB thì đó là kênh R, G, B; màn BGR thì đỏ nằm bên phải.
    let bgr = aa == Antialias::LcdBgr;
    let data = cover.chunks_exact(4).flat_map(|p| if bgr { [p[2], p[1], p[0]] } else { [p[0], p[1], p[2]] }).collect();
    Some(GlyphMask { left, top, width, height, rgb: true, data })
}

fn translate(c: Command, dx: f32, dy: f32) -> Command {
    let t = |p: Point| Point::new(p.x + dx, p.y + dy);
    match c {
        Command::MoveTo(p) => Command::MoveTo(t(p)),
        Command::LineTo(p) => Command::LineTo(t(p)),
        Command::QuadTo(a, b) => Command::QuadTo(t(a), t(b)),
        Command::CurveTo(a, b, p) => Command::CurveTo(t(a), t(b), t(p)),
        Command::Close => Command::Close,
    }
}

fn shape_coverage(c: f32, contrast: f32) -> f32 {
    if contrast == 1.0 { c } else { c.powf(1.0 / contrast) }
}

/// sRGB 8 bit → tuyến tính 0..1.
pub fn to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Tuyến tính 0..1 → sRGB 8 bit.
pub fn from_linear(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f32, y: f32, w: f32) -> Vec<Command> {
        vec![
            Command::MoveTo(Point::new(x, y)),
            Command::LineTo(Point::new(x + w, y)),
            Command::LineTo(Point::new(x + w, y + w)),
            Command::LineTo(Point::new(x, y + w)),
            Command::Close,
        ]
    }

    /// Font thật để test, nếu máy có. Không có thì bỏ qua test đó.
    fn test_font() -> Option<Font> {
        let home = std::env::var("HOME").ok()?;
        [
            format!("{home}/Library/Fonts/RobotoMonoNerdFontPropo-Regular.ttf"),
            "/System/Library/Fonts/SFNS.ttf".to_string(),
            "/usr/share/fonts/TTF/DejaVuSans.ttf".to_string(),
        ]
        .iter()
        .find_map(|p| Font::from_file(p, 0).ok().flatten())
    }

    #[test]
    fn variable_weight_and_fallback_font() {
        let home = std::env::var("HOME").unwrap_or_default();
        let (Some(sans), Some(icons)) = (
            Font::from_file("/System/Library/Fonts/SFNS.ttf", 0).ok().flatten(),
            Font::from_file(format!("{home}/Library/Fonts/RobotoMonoNerdFont-Regular.ttf"), 0).ok().flatten(),
        ) else {
            return; // máy không có hai font này
        };
        let s = Settings::RECOMMENDED;
        // Font biến thiên: bản đậm rộng hơn bản thường.
        let regular = sans.with_variations(&[("wght", 400.0)]);
        let bold = sans.with_variations(&[("wght", 700.0)]);
        let w_regular = Renderer::new(regular.clone(), s).measure("Background apps", 14.0);
        let w_bold = Renderer::new(bold, s).measure("Background apps", 14.0);
        assert!(w_bold > w_regular + 1.0, "đậm {w_bold} / thường {w_regular}");
        // Biểu tượng Nerd Font: font chữ không có, font dự phòng có.
        let speaker = '\u{f028}';
        assert!(!regular.has_char(speaker) && icons.has_char(speaker));
        let mut r = Renderer::new(regular, s).with_fallback(icons);
        assert_eq!(r.runs("Vol \u{f028} 50%").iter().map(|(slot, t)| (*slot, *t)).collect::<Vec<_>>(), [(0, "Vol "), (1, "\u{f028} "), (0, "50%")]);
        assert_eq!(r.runs("Tiếng Việt").len(), 1, "dấu tiếng Việt đi cùng chữ gốc");
        let mut c = Canvas::new(80, 30, [0, 0, 0]);
        let w = c.draw_text_with(&mut r, &speaker.to_string(), 16.0, 4.0, 22.0, [255, 255, 255]);
        assert!(w > 4.0 && c.pixels.iter().any(|&p| p > 128), "biểu tượng được vẽ từ font dự phòng");
    }

    #[test]
    fn lucide_icons_sit_in_the_middle_of_the_line() {
        let text_font = Font::find(UI_FONT_FILE).or_else(|| Font::find("DejaVuSans.ttf"));
        let (Some(text_font), Some(lucide)) = (text_font, Font::find(LUCIDE_FONT_FILE)) else {
            return; // máy không có font
        };
        let size = 20.0;
        let lm = text_font.line_metrics(size);
        let mut r = Renderer::new(text_font, Settings::RECOMMENDED).with_icon_font(lucide.clone());
        assert_eq!(r.runs("A\u{e167} 5").iter().map(|(slot, t)| (*slot, *t)).collect::<Vec<_>>(), [(0, "A"), (1, "\u{e167} "), (0, "5")]);
        // Ô vuông (lucide "square") vẽ với đường chân chữ để dòng chữ nằm giữa quanh y = 30: tâm hình
        // cũng ở y = 30.
        let mut c = Canvas::new(60, 60, [0, 0, 0]);
        let baseline = (30.0 + (lm.ascent - lm.descent) / 2.0).round();
        c.draw_text_with(&mut r, "\u{e167}", size, 10.0, baseline, [255, 255, 255]);
        let rows: Vec<u32> = (0..c.height).filter(|&y| (0..c.width).any(|x| c.pixels[((y * c.width + x) * 3) as usize] > 128)).collect();
        let (top, bottom) = (*rows.first().unwrap() as f32, *rows.last().unwrap() as f32);
        assert!(((top + bottom + 1.0) / 2.0 - 30.0).abs() <= 1.5, "biểu tượng từ y = {top} tới {bottom}");
        // Ký tự vùng dùng riêng lấy từ font biểu tượng trước, kể cả khi font chính có ký tự đó
        // (Nerd Font gán U+E0BD cho một hình Powerline, Lucide cho "fast-forward").
        if let Some(nerd) = Font::find(ICON_FONT_FILE).filter(|f| f.has_char('\u{e0bd}')) {
            let r = Renderer::new(nerd, Settings::RECOMMENDED).with_icon_font(lucide);
            assert_eq!(r.runs("\u{e0bd}")[0].0, 1);
            assert_eq!(r.runs("a")[0].0, 0);
        }
    }

    #[test]
    fn srgb_round_trip() {
        for v in 0..=255u8 {
            assert_eq!(from_linear(to_linear(v)), v);
        }
    }

    #[test]
    fn square_on_pixel_grid_is_fully_covered() {
        let m = rasterize(&square(10.0, 10.0, 4.0), 0.0, Antialias::Gray).unwrap();
        let (cx, cy) = ((10 - m.left) as u32, (10 - m.top) as u32);
        assert_eq!(m.coverage(cx + 1, cy + 1), [1.0; 3]);
        assert_eq!(m.coverage(cx - 1, cy), [0.0; 3]);
    }

    #[test]
    fn darken_widens_shape() {
        let thin = rasterize(&square(10.0, 10.0, 4.0), 0.0, Antialias::Gray).unwrap();
        let bold = rasterize(&square(10.0, 10.0, 4.0), 0.5, Antialias::Gray).unwrap();
        let sum = |m: &GlyphMask| m.data.iter().map(|&v| v as u32).sum::<u32>();
        assert!(sum(&bold) > sum(&thin));
    }

    #[test]
    fn lcd_lights_the_subpixels_next_to_an_edge() {
        // Ô vuông x = 10.5…14.5. Mỗi kênh là độ phủ của ô dịch 0,3 px: điểm ảnh 10 (mép trái của ô
        // nằm giữa nó) sáng điểm con xanh bên phải nhiều nhất, điểm ảnh 14 sáng điểm con đỏ bên trái.
        let near = |c: [f32; 3], want: [f32; 3]| c.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02);
        let m = rasterize(&square(10.5, 10.0, 4.0), 0.0, Antialias::Lcd).unwrap();
        let at = |m: &GlyphMask, x: i32| m.coverage((x - m.left) as u32, (11 - m.top) as u32);
        assert!(near(at(&m, 10), [0.2, 0.5, 0.8]), "{:?}", at(&m, 10));
        assert!(near(at(&m, 12), [1.0, 1.0, 1.0]));
        assert!(near(at(&m, 14), [0.8, 0.5, 0.2]), "{:?}", at(&m, 14));
        // Màn BGR thì đỏ với xanh đổi chỗ.
        let bgr = rasterize(&square(10.5, 10.0, 4.0), 0.0, Antialias::LcdBgr).unwrap();
        assert!(near(at(&bgr, 10), [0.8, 0.5, 0.2]));
        // Mép trùng lưới điểm ảnh: như Zed, ảnh chỉ rộng bằng khung nét nên không có viền màu ra ngoài.
        let aligned = rasterize(&square(10.0, 10.0, 4.0), 0.0, Antialias::Lcd).unwrap();
        assert_eq!((aligned.left, aligned.width), (10, 4));
        assert!(near(at(&aligned, 10), [0.7, 1.0, 1.0]) && near(at(&aligned, 13), [1.0, 1.0, 0.7]));
    }

    #[test]
    fn linear_blend_of_half_coverage() {
        let mut c = Canvas::new(1, 1, [0, 0, 0]);
        let mask = GlyphMask { left: 0, top: 0, width: 1, height: 1, rgb: false, data: vec![128] };
        let s = Settings { contrast: 1.0, ..Settings::CLASSIC };
        c.composite(0, 0, &mask, [255, 255, 255], &s);
        // 50% ánh sáng tuyến tính ≈ 188 trong sRGB, sáng hơn hẳn 128 của cách trộn sRGB.
        assert!((186..=189).contains(&c.pixels[0]), "{}", c.pixels[0]);
    }

    #[test]
    fn gamma_ratios_match_zed() {
        // Zed: get_gamma_correction_ratios(1.8), giá trị mặc định của ZED_FONTS_GAMMA.
        let g = gamma_ratios(1.8);
        let want = [0.148054, -0.894595, 1.475908, -0.324668];
        assert!(g.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5), "{g:?}");
        assert_eq!(gamma_ratios(1.0), [0.0; 4], "gamma 1.0 không chỉnh gì");
        assert_eq!(gamma_ratios(9.0), gamma_ratios(2.2));
    }

    #[test]
    fn directwrite_blend_of_half_coverage() {
        let blend = |fg: Rgb, bg: Rgb, rgb: bool, settings: Settings| {
            let mut c = Canvas::new(1, 1, bg);
            let data = if rgb { vec![128; 3] } else { vec![128] };
            let mask = GlyphMask { left: 0, top: 0, width: 1, height: 1, rgb, data };
            c.composite(0, 0, &mask, fg, &settings);
            [c.pixels[0], c.pixels[1], c.pixels[2]]
        };
        // Chữ trắng trên nền đen: độ phủ 0.502 thành 0.696 (không tăng tương phản vì chữ sáng),
        // giữa trộn sRGB thẳng (128) và trộn tuyến tính (188).
        let white = blend([255; 3], [0; 3], true, Settings::ZED_LCD);
        assert!(white.iter().all(|&v| (177..=178).contains(&v)), "{white:?}");
        assert_eq!(blend([255; 3], [0; 3], false, Settings::ZED_GRAY), white, "xám: cùng phép chỉnh");
        // Chữ đen trên nền trắng: tăng tương phản 0.5 (0.502 → 0.602), rồi chỉnh gamma (→ 0.395).
        let black = blend([0; 3], [255; 3], true, Settings::ZED_LCD);
        assert!(black.iter().all(|&v| (153..=155).contains(&v)), "{black:?}");
        // Độ phủ 0 giữ nguyên nền, độ phủ đầy là đúng màu chữ.
        let mut c = Canvas::new(2, 1, [40, 40, 40]);
        let mask = GlyphMask { left: 0, top: 0, width: 2, height: 1, rgb: true, data: vec![0, 0, 0, 255, 255, 255] };
        c.composite(0, 0, &mask, [200, 220, 90], &Settings::ZED_LCD);
        assert_eq!(c.pixels, [40, 40, 40, 200, 220, 90]);
    }

    #[test]
    fn settings_from_environment_values() {
        assert_eq!(Settings::parse(None, None, None), Settings::RECOMMENDED);
        assert_eq!(Settings::RECOMMENDED, Settings::ZED_LCD);
        assert_eq!(Settings::parse(Some("gray"), None, None), Settings::ZED_GRAY);
        assert_eq!(Settings::parse(Some(" BGR "), None, None).antialias, Antialias::LcdBgr);
        assert_eq!(Settings::parse(Some("classic"), Some("2.0"), None), Settings::CLASSIC, "gamma chỉ cho DirectWrite");
        assert_eq!(Settings::parse(Some("lạ"), None, None), Settings::ZED_LCD);
        let tuned = Settings::parse(None, Some("3"), Some("0.8"));
        assert_eq!(tuned.blend, Blend::DirectWrite { gamma: 2.2, enhanced_contrast: 0.8 });
        assert_eq!(Settings::parse(None, Some("x"), Some("-1")).blend, Blend::DirectWrite { gamma: 1.8, enhanced_contrast: 0.0 });
    }

    #[test]
    fn wrap_respects_width_and_keeps_words() {
        let Some(font) = test_font() else { return };
        let mut r = Renderer::new(font, Settings::RECOMMENDED);
        let text = "Tiếng Việt có dấu: Nguyễn Quỳnh, thuở ấy, ước mơ";
        let lines = r.wrap(text, 13.0, 120.0);
        assert!(lines.len() > 1);
        for l in &lines {
            assert!(r.measure(l, 13.0) <= 120.5, "{l:?}");
        }
        assert_eq!(lines.join(" "), text);
    }

    #[test]
    fn coverage_has_ink_and_room_for_marks() {
        let Some(font) = test_font() else { return };
        let mut r = Renderer::new(font, Settings::RECOMMENDED);
        let cov = r.render_lines(&["Ễ".to_string()], 16.0, 21.0);
        assert!(cov.data.iter().any(|&a| a > 200), "phải có điểm ảnh đậm");
        // Ảnh phủ trọn glyph: hàng trên cùng và dưới cùng đều trống (có lề).
        let w = cov.width as usize;
        assert!(cov.data[..w].iter().all(|&a| a == 0));
        assert!(cov.data[cov.data.len() - w..].iter().all(|&a| a == 0));
    }

    #[test]
    fn cached_render_matches_fresh_render() {
        let Some(font) = test_font() else { return };
        let lines = vec!["Nguyễn Ưỡng".to_string()];
        let mut a = Renderer::new(font.clone(), Settings::RECOMMENDED);
        let first = a.render_lines(&lines, 13.0, 17.0);
        let second = a.render_lines(&lines, 13.0, 17.0);
        let fresh = Renderer::new(font, Settings::RECOMMENDED).render_lines(&lines, 13.0, 17.0);
        assert_eq!(first, second);
        assert_eq!(first, fresh);
    }
}
