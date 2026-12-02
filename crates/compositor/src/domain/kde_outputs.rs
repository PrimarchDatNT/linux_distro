//! Thiết lập màn hình KDE đã lưu (`~/.config/kwinoutputconfig.json`, chỉnh ở System Settings →
//! Display): chế độ hiển thị và tỉ lệ của từng màn hình, nhận ra màn hình theo EDID như KWin. Phiên
//! này dùng lại, để cắm TV hay màn hình nào cũng ra đúng độ phân giải, tỉ lệ như bên KDE.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// Một màn hình KDE đã lưu.
#[derive(Clone, Debug, PartialEq)]
pub struct KdeOutput {
    /// Mã nhận dạng theo EDID, cách KWin tạo (xem [`edid_identifier`]).
    pub identifier: String,
    /// Cổng lúc lưu (`HDMI-A-1`): chỉ dùng để chọn khi có hai màn hình cùng mã.
    pub connector: String,
    /// Chế độ đã chọn: rộng, cao, tần số (mHz). `None`: để KDE tự chọn.
    pub mode: Option<(u16, u16, i32)>,
    pub scale: Option<f64>,
}

/// Mã nhận dạng màn hình từ EDID, giống KWin (`Edid::identifier`, qua libdisplay-info): hãng,
/// mã sản phẩm, số seri, tuần sản xuất, năm sản xuất, năm model; ví dụ `VSC 64576 146 22 2025 0`.
pub fn edid_identifier(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 || edid[..8] != [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
        return None;
    }
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let maker: String = [10, 5, 0].iter().map(|s| char::from(b'@' + ((id >> s) & 0x1f) as u8)).collect();
    let product = u16::from_le_bytes([edid[10], edid[11]]);
    let serial = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
    let (week, year) = (edid[16], edid[17] as u32 + 1990);
    // Tuần 0xFF: byte năm là năm model, không phải năm sản xuất.
    let (week, made, model) = if week == 0xff { (0, 0, year) } else { (if week <= 54 { week } else { 0 }, year, 0) };
    Some(format!("{maker} {product} {serial} {week} {made} {model}"))
}

/// Đọc nội dung `kwinoutputconfig.json`. File hỏng hay thiếu mục nào thì bỏ mục đó.
pub fn parse(json: &str) -> Vec<KdeOutput> {
    let Ok(serde_json::Value::Array(sections)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let outputs = sections.iter().find(|s| s["name"] == "outputs").and_then(|s| s["data"].as_array());
    outputs
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let identifier = o["edidIdentifier"].as_str()?.to_string();
            let mode = saved_mode(&o["mode"]);
            let connector = o["connectorName"].as_str().unwrap_or_default().to_string();
            Some(KdeOutput { identifier, connector, mode, scale: o["scale"].as_f64().filter(|s| *s > 0.0) })
        })
        .collect()
}

/// Chế độ KDE lưu: rộng, cao, tần số (mHz). KWin ghi một trong hai dạng: `width`, `height`,
/// `refreshRate`; hoặc thông số quét (`cvt`: `hdisplay`, `vdisplay`, `clock` kHz, `htotal`, `vtotal`,
/// `flags` của DRM), tần số tính từ đó như kernel.
fn saved_mode(m: &serde_json::Value) -> Option<(u16, u16, i32)> {
    if let (Some(w), Some(h), Some(r)) = (m["width"].as_u64(), m["height"].as_u64(), m["refreshRate"].as_i64()) {
        return Some((u16::try_from(w).ok()?, u16::try_from(h).ok()?, i32::try_from(r).ok()?));
    }
    let c = &m["cvt"];
    let (w, h) = (u16::try_from(c["hdisplay"].as_u64()?).ok()?, u16::try_from(c["vdisplay"].as_u64()?).ok()?);
    let (clock_khz, htotal, vtotal) = (c["clock"].as_u64()?, c["htotal"].as_u64()?, c["vtotal"].as_u64()?);
    if htotal == 0 || vtotal == 0 {
        return None;
    }
    let mut mhz = clock_khz as f64 * 1_000_000.0 / (htotal * vtotal) as f64;
    // DRM_MODE_FLAG_INTERLACE (0x10): hai nửa khung mỗi khung; DBLSCAN (0x20): mỗi dòng quét hai lần.
    let flags = c["flags"].as_u64().unwrap_or(0);
    if flags & 0x10 != 0 {
        mhz *= 2.0;
    }
    if flags & 0x20 != 0 {
        mhz /= 2.0;
    }
    Some((w, h, mhz.round() as i32))
}

/// Màn hình đã lưu có mã `identifier`; có nhiều (hai màn cùng loại) thì cái từng cắm vào `connector`.
pub fn find<'a>(saved: &'a [KdeOutput], identifier: &str, connector: &str) -> Option<&'a KdeOutput> {
    let mut same = saved.iter().filter(|o| o.identifier == identifier);
    let first = same.next()?;
    Some(std::iter::once(first).chain(same).find(|o| o.connector == connector).unwrap_or(first))
}

/// Thiết lập KDE đã lưu cho màn hình có EDID `edid`, đang cắm vào `connector`.
pub fn load_for(edid: &[u8], connector: &str) -> Option<KdeOutput> {
    let identifier = edid_identifier(edid)?;
    let path = platform::xdg::config_home()?.join("kwinoutputconfig.json");
    let saved = parse(&std::fs::read_to_string(path).ok()?);
    find(&saved, &identifier, connector).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edid(maker: &str, product: u16, serial: u32, week: u8, year: u8) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
        let c: Vec<u16> = maker.bytes().map(|b| (b - b'@') as u16).collect();
        e[8..10].copy_from_slice(&((c[0] << 10) | (c[1] << 5) | c[2]).to_be_bytes());
        e[10..12].copy_from_slice(&product.to_le_bytes());
        e[12..16].copy_from_slice(&serial.to_le_bytes());
        e[16] = week;
        e[17] = year;
        e
    }

    #[test]
    fn identifier_matches_kwin() {
        assert_eq!(edid_identifier(&edid("VSC", 64576, 146, 22, 35)).as_deref(), Some("VSC 64576 146 22 2025 0"));
        assert_eq!(edid_identifier(&edid("@@@", 1379, 69649, 12, 27)).as_deref(), Some("@@@ 1379 69649 12 2017 0"));
        assert_eq!(edid_identifier(&edid("SAM", 1, 0, 0xff, 30)).as_deref(), Some("SAM 1 0 0 0 2020"), "tuần 0xFF: năm model");
        assert_eq!(edid_identifier(&[0; 128]), None, "không phải EDID");
    }

    #[test]
    fn saved_modes_and_scales() {
        let json = r#"[{"name":"outputs","data":[
            {"connectorName":"HDMI-A-1","edidIdentifier":"VSC 64576 146 22 2025 0","scale":1},
            {"connectorName":"HDMI-A-1","edidIdentifier":"@@@ 1379 69649 12 2017 0","mode":{"flags":1,"height":1080,"refreshRate":60000,"width":1920},"scale":1.25},
            {"connectorName":"DP-2","edidIdentifier":"@@@ 1379 69649 12 2017 0","mode":{"height":2160,"refreshRate":30000,"width":3840}},
            {"connectorName":"DP-3"},
            {"connectorName":"HDMI-A-1","edidIdentifier":"MEI 41622 16843009 0 2016 0","mode":{"cvt":{"clock":74250,"flags":5,"hdisplay":1280,"hskew":0,"hsyncEnd":1430,"hsyncStart":1390,"htotal":1650,"vdisplay":720,"vscan":0,"vsyncEnd":730,"vsyncStart":725,"vtotal":750},"flags":0},"scale":1},
            {"connectorName":"HDMI-A-1","edidIdentifier":"VSC 2","mode":{"cvt":{"clock":397980,"flags":5,"hdisplay":2560,"htotal":2680,"vdisplay":1440,"vtotal":1485}}}
        ]},{"name":"setups","data":[]}]"#;
        let saved = parse(json);
        assert_eq!(saved.len(), 5, "mục không có EDID bị bỏ");
        // Dạng thông số quét (cvt): TV Panasonic 720p @ 60 Hz, màn 2K @ 100 Hz.
        assert_eq!(find(&saved, "MEI 41622 16843009 0 2016 0", "HDMI-A-1").unwrap().mode, Some((1280, 720, 60_000)));
        assert_eq!(find(&saved, "VSC 2", "HDMI-A-1").unwrap().mode, Some((2560, 1440, 100_000)));
        assert_eq!(saved[0].mode, None, "KDE tự chọn");
        let tv = find(&saved, "@@@ 1379 69649 12 2017 0", "HDMI-A-1").unwrap();
        assert_eq!((tv.mode, tv.scale), (Some((1920, 1080, 60000)), Some(1.25)));
        assert_eq!(find(&saved, "@@@ 1379 69649 12 2017 0", "DP-2").unwrap().mode, Some((3840, 2160, 30000)), "cùng mã: theo cổng");
        assert_eq!(find(&saved, "@@@ 1379 69649 12 2017 0", "HDMI-A-2").unwrap().connector, "HDMI-A-1", "cổng khác: cái đầu");
        assert!(find(&saved, "khác", "HDMI-A-1").is_none());
        assert!(parse("không phải json").is_empty());
    }
}
