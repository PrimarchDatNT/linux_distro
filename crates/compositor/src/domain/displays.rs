//! Chế độ hiển thị và tỉ lệ của từng màn hình: chọn lúc cắm vào, và thiết lập TRE nhớ cho từng màn
//! hình (đổi bằng `tre --output`), lưu ở `~/.config/tre/outputs.json`.
//!
//! Nhớ theo EDID (cùng mã nhận dạng như KWin, [`edid_identifier`]), không theo cổng: TV 4K và màn
//! 2K cắm cùng một cổng HDMI vẫn giữ chế độ, tỉ lệ riêng của mình.

use serde_json::{Value, json};

use crate::domain::config::{ModeChoice, ModeInfo, pick_mode};
use crate::domain::tv::{self, VideoCapability};

pub use crate::domain::kde_outputs::edid_identifier;

/// Chế độ đã chọn: rộng, cao, tần số (mHz).
pub type SavedMode = (u16, u16, i32);

/// Thiết lập TRE nhớ cho một màn hình.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    /// Mã nhận dạng theo EDID.
    pub identifier: String,
    /// Tên màn hình (trong EDID) lúc lưu, cho người đọc file.
    pub name: String,
    pub mode: Option<SavedMode>,
    pub scale: Option<f64>,
}

/// Đọc nội dung `outputs.json`. File hỏng thì coi như rỗng, mục hỏng thì bỏ.
pub fn parse(json: &str) -> Vec<Saved> {
    let Ok(root) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let Some(list) = root["outputs"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|o| {
            let identifier = o["identifier"].as_str()?.to_string();
            let m = &o["mode"];
            let mode = match (m["width"].as_u64(), m["height"].as_u64(), m["refresh_mhz"].as_i64()) {
                (Some(w), Some(h), Some(r)) => Some((u16::try_from(w).ok()?, u16::try_from(h).ok()?, i32::try_from(r).ok()?)),
                _ => None,
            };
            let scale = o["scale"].as_f64().filter(|s| *s > 0.0);
            Some(Saved { identifier, name: o["name"].as_str().unwrap_or_default().to_string(), mode, scale })
        })
        .collect()
}

/// Nội dung `outputs.json` cho danh sách `saved`.
pub fn to_json(saved: &[Saved]) -> String {
    let list: Vec<Value> = saved
        .iter()
        .map(|s| {
            let mut o = json!({ "identifier": s.identifier, "name": s.name });
            if let Some((w, h, r)) = s.mode {
                o["mode"] = json!({ "width": w, "height": h, "refresh_mhz": r });
            }
            if let Some(scale) = s.scale {
                o["scale"] = json!(scale);
            }
            o
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&json!({ "outputs": list })).unwrap_or_default();
    text.push('\n');
    text
}

/// Ghi thiết lập mới cho màn hình `identifier`: `mode`, `scale` là `None` thì bỏ (về tự chọn).
/// Không còn gì để nhớ thì xoá mục đó.
pub fn remember(saved: &mut Vec<Saved>, identifier: &str, name: &str, mode: Option<SavedMode>, scale: Option<f64>) {
    saved.retain(|s| s.identifier != identifier);
    if mode.is_some() || scale.is_some() {
        saved.push(Saved { identifier: identifier.to_string(), name: name.to_string(), mode, scale });
    }
}

/// File TRE nhớ thiết lập màn hình: `~/.config/tre/outputs.json`.
pub fn saved_path() -> Option<std::path::PathBuf> {
    platform::xdg::app_config_dir().map(|d| d.join("outputs.json"))
}

/// Đọc các thiết lập TRE đã nhớ (chưa có file thì rỗng).
pub fn load_saved() -> Vec<Saved> {
    saved_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

/// Ghi lại các thiết lập: ghi ra file tạm rồi đổi tên, để file không bao giờ dở dang.
pub fn store_saved(saved: &[Saved]) -> std::io::Result<()> {
    let path = saved_path().ok_or_else(|| std::io::Error::other("không biết thư mục cấu hình (thiếu HOME)"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, to_json(saved))?;
    std::fs::rename(&tmp, &path)
}

/// Màn hình là ai, đọc từ EDID lúc cắm vào (gắn vào `Output`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    /// Mã nhận dạng theo EDID; `None` nếu màn hình không báo EDID (không nhớ được thiết lập).
    pub identifier: Option<String>,
    /// Tên màn hình trong EDID, rỗng nếu không có.
    pub label: String,
    pub known: Known,
}

/// Những gì biết về màn hình lúc cắm vào, để chọn chế độ (lúc cắm, và khi đổi về `auto`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// TRE đã nhớ cho màn hình này.
    pub saved: Option<Saved>,
    /// Chế độ, tỉ lệ KDE đã lưu cho màn hình này (`kwinoutputconfig.json`).
    pub kde_mode: Option<SavedMode>,
    pub kde_scale: Option<f64>,
    /// Cách TV quét chế độ IT / CE (TV báo trong EDID).
    pub tv: Option<VideoCapability>,
}

/// Chế độ khi cắm màn hình vào: ghi trong file cấu hình (`mode.<cổng>`), không có thì TRE đã nhớ
/// (`tre --output`), rồi KDE đã lưu, rồi chế độ để TV không cắt mép, cuối cùng là tự chọn. Kèm lời
/// giải thích cho log.
pub fn initial_mode(modes: &[ModeInfo], configured: Option<ModeChoice>, known: &Known) -> (ModeChoice, &'static str) {
    let exact = |(width, height, refresh): SavedMode| ModeChoice::Exact { width, height, refresh_hz: Some(refresh as f64 / 1000.0) };
    if let Some(c) = configured {
        return (c, "cấu hình");
    }
    if let Some(m) = known.saved.as_ref().and_then(|s| s.mode) {
        return (exact(m), "đã nhớ");
    }
    let automatic = automatic_mode(modes, known.tv);
    if let Some(m) = known.kde_mode {
        // KWin lưu chế độ cho mọi màn hình nó từng thấy, kể cả khi người dùng không chỉnh gì: đúng độ
        // phân giải màn hình đề nghị thì coi là KDE tự chọn. TV cần chế độ khác để không cắt mép thì
        // dùng chế độ đó; người dùng chọn độ phân giải khác trong KDE thì vẫn theo KDE.
        let preferred = modes.iter().find(|x| x.preferred).map(|x| (x.width, x.height));
        if automatic.0 != ModeChoice::Auto && preferred == Some((m.0, m.1)) {
            return automatic;
        }
        return (exact(m), "như KDE");
    }
    automatic
}

/// Chế độ tự chọn: để TV không cắt mép nếu cần (`domain::tv`), không thì độ phân giải đề nghị ở tần
/// số cao nhất.
pub fn automatic_mode(modes: &[ModeInfo], tv: Option<VideoCapability>) -> (ModeChoice, &'static str) {
    match tv.and_then(|cap| tv::underscanned_mode(modes, cap)) {
        Some(i) => {
            let m = modes[i];
            (ModeChoice::Exact { width: m.width, height: m.height, refresh_hz: Some(m.refresh as f64 / 1000.0) }, "TV không cắt mép")
        }
        None => (ModeChoice::Auto, "tự chọn"),
    }
}

/// Chế độ trong `modes` cho lựa chọn `choice` (như [`pick_mode`]), báo lỗi dễ hiểu nếu không có.
pub fn find_mode(modes: &[ModeInfo], choice: ModeChoice) -> Result<usize, String> {
    pick_mode(modes, choice).ok_or_else(|| match choice {
        ModeChoice::Exact { width, height, .. } => format!("màn hình không có độ phân giải {width}x{height}"),
        _ => "màn hình không báo chế độ nào".to_string(),
    })
}

/// Tên màn hình ghi trong EDID (mô tả "Display Product Name"), ví dụ `Panasonic-TV`.
pub fn product_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    // Bốn khối mô tả 18 byte từ byte 54; khối tên: 3 byte 0, mã 0xFC, 1 byte 0, rồi 13 byte chữ.
    (0..4).find_map(|i| {
        let d = &edid[54 + i * 18..54 + (i + 1) * 18];
        if d[..3] != [0, 0, 0] || d[3] != 0xfc {
            return None;
        }
        // Chữ kết thúc ở '\n' (theo chuẩn) hoặc ở byte 0 (màn hình mini RTK chỉ ghi "\0"). Bỏ ký tự
        // điều khiển: tên đi vào wl_output, chuỗi có byte 0 làm wayland-server panic (cả phiên sập).
        let text: String = d[5..].iter().take_while(|&&b| b != b'\n' && b != 0).map(|&b| b as char).filter(|c| !c.is_control()).collect();
        Some(text.trim().to_string()).filter(|t| !t.is_empty())
    })
}

/// Chuỗi gửi qua Wayland (tên hãng, tên màn hình trong `wl_output`): không được có byte 0, không thì
/// wayland-server panic khi gửi cho app.
pub fn wayland_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// Hãng sản xuất trong EDID (mã PNP ba chữ, ví dụ `MEI`, `SAM`).
pub fn maker(edid: &[u8]) -> Option<String> {
    if edid.len() < 10 {
        return None;
    }
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let code: String = [10, 5, 0].iter().map(|s| char::from(b'@' + ((id >> s) & 0x1f) as u8)).collect();
    code.chars().all(|c| c.is_ascii_uppercase()).then_some(code)
}

/// Đọc `--scale`: `auto` (về tự chọn) hoặc một số dương.
pub fn parse_scale(value: &str) -> Option<Option<f64>> {
    match value {
        "auto" => Some(None),
        v => v.trim().trim_end_matches('%').parse::<f64>().ok().filter(|s| *s > 0.0).map(|s| {
            // Ghi kiểu phần trăm như KDE (200%): đổi ra hệ số.
            Some(if v.trim().ends_with('%') { s / 100.0 } else { s })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::tv::Scan;

    fn m(width: u16, height: u16, refresh: i32, preferred: bool) -> ModeInfo {
        ModeInfo { width, height, refresh, preferred, interlaced: false }
    }

    #[test]
    fn saved_settings_round_trip() {
        let mut saved = Vec::new();
        remember(&mut saved, "@@@ 1379 69649 12 2017 0", "SMART TV", Some((3840, 2160, 30_000)), Some(2.0));
        remember(&mut saved, "VSC 64576 146 22 2025 0", "VX2758-2K", None, Some(1.25));
        let back = parse(&to_json(&saved));
        assert_eq!(back, saved);
        // Đổi lại một màn hình: thay mục cũ; không còn gì để nhớ thì xoá.
        remember(&mut saved, "@@@ 1379 69649 12 2017 0", "SMART TV", None, Some(2.0));
        assert_eq!(saved.iter().filter(|s| s.identifier.starts_with("@@@")).count(), 1);
        remember(&mut saved, "VSC 64576 146 22 2025 0", "VX2758-2K", None, None);
        assert_eq!(saved.len(), 1);
        assert_eq!(parse("hỏng"), Vec::new());
        assert_eq!(parse(r#"{"outputs":[{"name":"thiếu mã"},{"identifier":"A","mode":{"width":-1}}]}"#).len(), 1);
    }

    #[test]
    fn initial_mode_order() {
        let modes = [m(1920, 1080, 60_000, true), m(3840, 2160, 30_000, false), m(1366, 768, 59_790, false)];
        let saved = Saved { identifier: "X".into(), name: String::new(), mode: Some((3840, 2160, 30_000)), scale: None };
        let known = Known { saved: Some(saved), kde_mode: Some((1920, 1080, 60_000)), ..Default::default() };
        let configured = ModeChoice::Exact { width: 1920, height: 1080, refresh_hz: None };
        assert_eq!(initial_mode(&modes, Some(configured), &known), (configured, "cấu hình"));
        assert_eq!(initial_mode(&modes, None, &known).1, "đã nhớ");
        let kde_only = Known { saved: None, ..known.clone() };
        assert_eq!(initial_mode(&modes, None, &kde_only).1, "như KDE");
        assert_eq!(initial_mode(&modes, None, &Known::default()), (ModeChoice::Auto, "tự chọn"));
        // TV 720p "HD ready": chế độ IT 1366×768.
        let tv_modes = [m(1280, 720, 60_000, true), m(1366, 768, 59_790, false)];
        let tv = Known { tv: Some(VideoCapability { it: Scan::Underscan, ce: Scan::Both }), ..Default::default() };
        let (choice, why) = initial_mode(&tv_modes, None, &tv);
        assert_eq!(why, "TV không cắt mép");
        assert_eq!(pick_mode(&tv_modes, choice), Some(1));
        // KDE tự lưu 720p (độ phân giải TV đề nghị) cho TV đó: vẫn chọn chế độ không cắt mép.
        let kde_auto = Known { kde_mode: Some((1280, 720, 60_000)), ..tv.clone() };
        assert_eq!(initial_mode(&tv_modes, None, &kde_auto).1, "TV không cắt mép");
        // Người dùng chọn độ phân giải khác trong KDE: theo KDE.
        let tv_full = [m(1280, 720, 60_000, true), m(1366, 768, 59_790, false), m(1920, 1080, 60_000, false)];
        let kde_choice = Known { kde_mode: Some((1920, 1080, 60_000)), ..tv.clone() };
        assert_eq!(initial_mode(&tv_full, None, &kde_choice).1, "như KDE");
        // Màn hình không phải TV kiểu đó: chế độ KDE lưu luôn được dùng.
        assert_eq!(initial_mode(&modes, None, &Known { kde_mode: Some((1920, 1080, 60_000)), ..Default::default() }).1, "như KDE");
    }

    #[test]
    fn missing_mode_is_explained() {
        let modes = [m(1920, 1080, 60_000, true)];
        let err = find_mode(&modes, ModeChoice::Exact { width: 3840, height: 2160, refresh_hz: Some(60.0) }).unwrap_err();
        assert!(err.contains("3840x2160"), "{err}");
        assert_eq!(find_mode(&modes, ModeChoice::Auto), Ok(0));
    }

    #[test]
    fn edid_names() {
        let mut e = vec![0u8; 128];
        e[8..10].copy_from_slice(&(((13u16) << 10) | (5 << 5) | 9).to_be_bytes()); // MEI
        let name = b"Panasonic-TV\n";
        e[54 + 18..54 + 18 + 5].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        e[54 + 18 + 5..54 + 36].copy_from_slice(name);
        assert_eq!(product_name(&e).as_deref(), Some("Panasonic-TV"));
        assert_eq!(maker(&e).as_deref(), Some("MEI"));
        assert_eq!(product_name(&e[..100]), None);
        let mut blank = e.clone();
        blank[8..10].copy_from_slice(&[0, 0]);
        assert_eq!(maker(&blank), None, "mã hãng không hợp lệ (@@@)");

        // Màn hình mini RTK 3840×2400: khối tên chỉ có byte 0, không có '\n'.
        let mut nul = e.clone();
        nul[54 + 18 + 5..54 + 36].copy_from_slice(&[0; 13]);
        assert_eq!(product_name(&nul), None, "không có tên");
        nul[54 + 18 + 5..54 + 18 + 9].copy_from_slice(b"Mini");
        assert_eq!(product_name(&nul).as_deref(), Some("Mini"), "dừng ở byte 0");
        assert_eq!(wayland_text("a\0b\x07"), "ab");
    }

    #[test]
    fn scale_values() {
        assert_eq!(parse_scale("2"), Some(Some(2.0)));
        assert_eq!(parse_scale("150%"), Some(Some(1.5)));
        assert_eq!(parse_scale("auto"), Some(None));
        assert_eq!(parse_scale("0"), None);
        assert_eq!(parse_scale("to"), None);
    }
}
