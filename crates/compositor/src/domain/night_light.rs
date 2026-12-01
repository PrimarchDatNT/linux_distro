//! Night Light (như KDE): ban đêm màn hình ngả vàng để đỡ chói mắt. Module này chỉ tính: thiết lập
//! (đọc từ Night Light của KDE, cấu hình của distro và lần bật/tắt gần nhất), nhiệt độ màu lúc này
//! theo lịch, và bảng gamma cho card màn hình. Việc đặt bảng gamma lên màn hình ở `backend::udev`.
//!
//! - Thiết lập của KDE: nhóm `[NightColor]` trong `~/.config/kwinrc` (`Active`, `Mode`,
//!   `NightTemperature`, giờ bắt đầu, toạ độ). Không có nhóm này thì bật lên là ngả vàng luôn.
//! - Bật/tắt và nhiệt độ chỉnh trong trung tâm điều khiển được nhớ ở
//!   `~/.local/state/linux-distro/night-light`, ưu tiên hơn thiết lập của KDE.
//! - Lịch đặt trong cấu hình (`night-light = always | sun | 19:00-06:00`) ưu tiên hơn lịch của KDE.
//!
//! Màu ở mỗi nhiệt độ: điểm trắng của vật đen (công thức Kim et al. cho đường Planck), đổi sang
//! sRGB, so với điểm trắng 6500 K (D65, không đổi màu gì).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use chrono::{Datelike, NaiveDate};

/// Không đổi màu gì (điểm trắng chuẩn sRGB).
pub const NEUTRAL: u32 = 6500;
/// Nhiệt độ thấp nhất cho phép (như KDE).
pub const MIN_TEMP: u32 = 1000;
/// Nhiệt độ ban đêm mặc định (như KDE).
pub const DEFAULT_NIGHT: u32 = 4500;
/// Thời gian chuyển dần từ ngày sang đêm và ngược lại, phút (như KDE).
pub const DEFAULT_TRANSITION: u32 = 30;
const DAY_MINUTES: f64 = 1440.0;

/// Lúc nào màn hình ngả vàng.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Schedule {
    /// Luôn ngả vàng khi bật (KDE: "Always on night light").
    Always,
    /// Từ `evening` tới `morning` (phút tính từ 0 giờ), chuyển dần trong `transition` phút kể từ
    /// mỗi mốc (KDE: "Custom times").
    Times { evening: u32, morning: u32, transition: u32 },
    /// Từ lúc mặt trời lặn tới lúc mọc ở toạ độ này (KDE: "Sunset and sunrise").
    Sun { lat: f64, lon: f64, transition: u32 },
}

impl Schedule {
    /// Đọc lịch trong cấu hình: `always`, `sun` (cần toạ độ của KDE, không có thì `None`) hoặc
    /// `19:00-06:00`.
    pub fn parse(value: &str, kde_location: Option<(f64, f64)>) -> Option<Self> {
        match value.trim() {
            "always" => return Some(Self::Always),
            "sun" => return kde_location.map(|(lat, lon)| Self::Sun { lat, lon, transition: DEFAULT_TRANSITION }),
            _ => {}
        }
        let (a, b) = value.split_once('-')?;
        Some(Self::Times { evening: parse_clock(a)?, morning: parse_clock(b)?, transition: DEFAULT_TRANSITION })
    }
}

/// `19:00`, `7:30` → phút từ 0 giờ.
fn parse_clock(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Giờ của KDE (`EveningBeginFixed=1800`) → phút từ 0 giờ.
fn parse_kde_clock(s: &str) -> Option<u32> {
    let n: u32 = s.trim().parse().ok()?;
    let (h, m) = (n / 100, n % 100);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Thiết lập Night Light đang dùng.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Nhiệt độ ban đêm, độ K.
    pub night: u32,
    pub schedule: Schedule,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, night: DEFAULT_NIGHT, schedule: Schedule::Always }
    }
}

/// Phần thiết lập đọc được từ Night Light của KDE.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Kde {
    pub active: Option<bool>,
    pub night: Option<u32>,
    pub schedule: Option<Schedule>,
    /// Toạ độ KDE đã biết (tự dò hay nhập tay), để dùng cho `night-light = sun`.
    pub location: Option<(f64, f64)>,
}

impl Kde {
    /// Đọc nhóm `[NightColor]` của `kwinrc`.
    pub fn parse(kwinrc: &str) -> Self {
        let get = |key: &str| platform::keyfile::get(kwinrc, "NightColor", key);
        let num = |key: &str| get(key).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
        let coords = |lat: &str, lon: &str| match (num(lat), num(lon)) {
            (Some(la), Some(lo)) if (-90.0..=90.0).contains(&la) && (-180.0..=180.0).contains(&lo) && (la, lo) != (0.0, 0.0) => Some((la, lo)),
            _ => None,
        };
        let auto = coords("LatitudeAuto", "LongitudeAuto");
        let fixed = coords("LatitudeFixed", "LongitudeFixed");
        let transition = num("TransitionTime").map_or(DEFAULT_TRANSITION, |t| t.clamp(1.0, 600.0) as u32);
        let has_group = platform::keyfile::entries(kwinrc).any(|e| e.group == "NightColor");
        // Mặc định của KDE là "Automatic" (theo vị trí tự dò).
        let mode = get("Mode").unwrap_or(if has_group { "Automatic" } else { "" });
        let sun = |at: Option<(f64, f64)>| at.map(|(lat, lon)| Schedule::Sun { lat, lon, transition });
        let schedule = match mode {
            "Constant" => Some(Schedule::Always),
            "Timings" => {
                let evening = get("EveningBeginFixed").and_then(parse_kde_clock).unwrap_or(18 * 60);
                let morning = get("MorningBeginFixed").and_then(parse_kde_clock).unwrap_or(6 * 60);
                Some(Schedule::Times { evening, morning, transition })
            }
            // Chưa biết toạ độ: dùng giờ mặc định của KDE.
            "Location" => sun(fixed).or(Some(Schedule::Times { evening: 18 * 60, morning: 6 * 60, transition })),
            "Automatic" => sun(auto).or(Some(Schedule::Times { evening: 18 * 60, morning: 6 * 60, transition })),
            _ => None,
        };
        Self {
            active: get("Active").map(|v| v == "true"),
            night: num("NightTemperature").map(|t| (t as u32).clamp(MIN_TEMP, NEUTRAL)),
            schedule,
            location: auto.or(fixed),
        }
    }
}

/// Lần bật/tắt và nhiệt độ chọn gần nhất trong trung tâm điều khiển (file trạng thái).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub enabled: Option<bool>,
    pub night: Option<u32>,
}

impl Saved {
    pub fn parse(text: &str) -> Self {
        let get = |key: &str| platform::keyfile::entries(text).find(|e| e.key == key).map(|e| e.value);
        Self {
            enabled: get("enabled").and_then(|v| v.parse().ok()),
            night: get("temperature").and_then(|v| v.parse::<u32>().ok()).map(|t| t.clamp(MIN_TEMP, NEUTRAL)),
        }
    }

    pub fn format(settings: &Settings) -> String {
        format!("enabled={}\ntemperature={}\n", settings.enabled, settings.night)
    }
}

/// Gộp các nguồn: lần chọn gần nhất trong trung tâm điều khiển, rồi cấu hình (lịch), rồi KDE.
pub fn resolve(saved: Saved, configured: Option<Schedule>, kde: Kde) -> Settings {
    Settings {
        enabled: saved.enabled.or(kde.active).unwrap_or(false),
        night: saved.night.or(kde.night).unwrap_or(DEFAULT_NIGHT),
        schedule: configured.or(kde.schedule).unwrap_or(Schedule::Always),
    }
}

/// Mặt trời trong một ngày ở một nơi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SunDay {
    /// Giờ mọc, giờ lặn (phút từ 0 giờ, giờ địa phương).
    Normal { rise: f64, set: f64 },
    /// Không lặn cả ngày (mùa hè ở vùng cực).
    AlwaysUp,
    /// Không mọc cả ngày (mùa đông ở vùng cực).
    AlwaysDown,
}

/// Giờ mặt trời mọc, lặn ngày `date` ở vĩ độ `lat`, kinh độ `lon` (độ), múi giờ lệch UTC
/// `utc_offset` phút. Công thức gần đúng của NOAA (sai vài phút).
pub fn sun_day(date: NaiveDate, lat: f64, lon: f64, utc_offset: i32) -> SunDay {
    use std::f64::consts::PI;
    let n = date.ordinal() as f64;
    let g = 2.0 * PI / 365.0 * (n - 1.0 + 0.5);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let phi = lat.to_radians();
    let cos_ha = 90.833f64.to_radians().cos() / (phi.cos() * decl.cos()) - phi.tan() * decl.tan();
    if cos_ha < -1.0 {
        return SunDay::AlwaysUp;
    }
    if cos_ha > 1.0 {
        return SunDay::AlwaysDown;
    }
    let ha = cos_ha.acos().to_degrees();
    let local = |utc: f64| (utc + utc_offset as f64).rem_euclid(DAY_MINUTES);
    SunDay::Normal { rise: local(720.0 - 4.0 * (lon + ha) - eqtime), set: local(720.0 - 4.0 * (lon - ha) - eqtime) }
}

/// Ban đêm hôm nay theo lịch: (bắt đầu chuyển sang đêm, bắt đầu chuyển về ngày, thời gian chuyển),
/// phút từ 0 giờ. `None`: luôn là đêm (`Always`, hay mặt trời không mọc). `Some(None)`: không có
/// đêm (mặt trời không lặn).
fn night_window(schedule: Schedule, date: NaiveDate, utc_offset: i32) -> Option<Option<(f64, f64, f64)>> {
    match schedule {
        Schedule::Always => None,
        Schedule::Times { evening, morning, transition } => Some(Some((evening as f64, morning as f64, transition as f64))),
        Schedule::Sun { lat, lon, transition } => match sun_day(date, lat, lon, utc_offset) {
            // Chuyển sang đêm bắt đầu lúc mặt trời lặn; chuyển về ngày xong đúng lúc mặt trời mọc.
            SunDay::Normal { rise, set } => {
                let t = transition as f64;
                Some(Some((set, (rise - t).rem_euclid(DAY_MINUTES), t)))
            }
            SunDay::AlwaysUp => Some(None),
            SunDay::AlwaysDown => None,
        },
    }
}

/// Mức "đêm" lúc `minute` (phút từ 0 giờ): 0 là ngày, 1 là đêm, ở giữa là đang chuyển.
pub fn night_amount(schedule: Schedule, date: NaiveDate, minute: f64, utc_offset: i32) -> f64 {
    let (evening, morning, t) = match night_window(schedule, date, utc_offset) {
        None => return 1.0,
        Some(None) => return 0.0,
        Some(Some(w)) => w,
    };
    let t = t.max(1.0);
    // Đêm dài từ lúc bắt đầu chuyển sang đêm tới lúc bắt đầu chuyển về ngày (có thể qua 0 giờ).
    let len = (morning - evening).rem_euclid(DAY_MINUTES);
    let since = (minute - evening).rem_euclid(DAY_MINUTES);
    if since < t.min(len) {
        since / t
    } else if since < len {
        1.0
    } else if since < len + t {
        let back = 1.0 - (since - len) / t;
        // Đêm ngắn hơn thời gian chuyển: chưa kịp đêm hẳn đã chuyển về.
        back.min(len / t)
    } else {
        0.0
    }
}

/// Nhiệt độ màu lúc này (độ K).
pub fn temperature_at(settings: &Settings, date: NaiveDate, minute: f64, utc_offset: i32) -> f64 {
    if !settings.enabled {
        return NEUTRAL as f64;
    }
    let night = settings.night.clamp(MIN_TEMP, NEUTRAL) as f64;
    let k = night_amount(settings.schedule, date, minute, utc_offset);
    NEUTRAL as f64 - (NEUTRAL as f64 - night) * k
}

/// Giờ bắt đầu và kết thúc ban đêm hôm nay ("18:00", "06:30") để hiện cho người dùng; `None` khi luôn
/// là đêm (luôn bật). Mặt trời không lặn cả ngày thì cả hai là "--:--".
pub fn schedule_text(schedule: Schedule, date: NaiveDate, utc_offset: i32) -> Option<(String, String)> {
    let clock = |m: f64| {
        let m = m.round().rem_euclid(DAY_MINUTES) as u32;
        format!("{:02}:{:02}", m / 60, m % 60)
    };
    match night_window(schedule, date, utc_offset)? {
        Some((evening, morning, t)) => Some((clock(evening), clock(morning + t))),
        None => Some(("--:--".into(), "--:--".into())),
    }
}

/// Màu của điểm trắng ở nhiệt độ `kelvin`, dưới dạng hệ số nhân cho đỏ, xanh lá, xanh dương (0–1,
/// đã mã hoá sRGB như giá trị trong bảng gamma). 6500 K là [1, 1, 1].
pub fn whitepoint(kelvin: f64) -> [f64; 3] {
    let t = kelvin.clamp(MIN_TEMP as f64, NEUTRAL as f64);
    if t >= NEUTRAL as f64 - 0.5 {
        return [1.0; 3];
    }
    let target = encoded_blackbody(t);
    let white = encoded_blackbody(NEUTRAL as f64);
    let rel = [target[0] / white[0], target[1] / white[1], target[2] / white[2]];
    let max = rel.iter().cloned().fold(f64::MIN, f64::max).max(1e-6);
    rel.map(|c| (c / max).clamp(0.0, 1.0))
}

/// Màu vật đen ở nhiệt độ `t`, sRGB đã mã hoá, kênh lớn nhất là 1.
fn encoded_blackbody(t: f64) -> [f64; 3] {
    // Toạ độ màu CIE 1931 trên đường Planck (Kim et al. 2002).
    let x = if t <= 4000.0 {
        -0.2661239e9 / t.powi(3) - 0.2343589e6 / t.powi(2) + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / t.powi(3) + 2.1070379e6 / t.powi(2) + 0.2226347e3 / t + 0.240390
    };
    let y = if t <= 2222.0 {
        -1.1063814 * x.powi(3) - 1.34811020 * x.powi(2) + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x.powi(3) - 1.37418593 * x.powi(2) + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x.powi(3) - 5.87338670 * x.powi(2) + 3.75112997 * x - 0.37001483
    };
    let (cx, cy, cz) = (x / y, 1.0, (1.0 - x - y) / y);
    let lin = [
        (3.2406 * cx - 1.5372 * cy - 0.4986 * cz).max(0.0),
        (-0.9689 * cx + 1.8758 * cy + 0.0415 * cz).max(0.0),
        (0.0557 * cx - 0.2040 * cy + 1.0570 * cz).max(0.0),
    ];
    let max = lin.iter().cloned().fold(f64::MIN, f64::max).max(1e-6);
    lin.map(|c| {
        let c = c / max;
        if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    })
}

/// Bảng gamma `len` mức cho mỗi kênh (giá trị 0–65535, như ioctl SETGAMMA của DRM).
pub fn ramps(len: usize, white: [f64; 3]) -> [Vec<u16>; 3] {
    let last = len.saturating_sub(1).max(1) as f64;
    white.map(|c| (0..len).map(|i| ((i as f64 / last) * c * 65535.0).round().clamp(0.0, 65535.0) as u16).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }

    #[test]
    fn whitepoint_gets_warmer_and_neutral_is_white() {
        assert_eq!(whitepoint(6500.0), [1.0, 1.0, 1.0]);
        let w = whitepoint(4500.0);
        assert_eq!(w[0], 1.0);
        assert!((0.85..0.93).contains(&w[1]) && (0.68..0.78).contains(&w[2]), "{w:?}");
        let warmer = whitepoint(3000.0);
        assert!(warmer[1] < w[1] && warmer[2] < w[2]);
        assert_eq!(whitepoint(500.0), whitepoint(1000.0), "không xuống dưới 1000 K");
    }

    #[test]
    fn ramps_scale_each_channel() {
        let [r, g, b] = ramps(256, [1.0, 0.5, 0.0]);
        assert_eq!((r.len(), r[0], r[255]), (256, 0, 65535));
        assert_eq!(g[255], 32768);
        assert!(b.iter().all(|&v| v == 0));
        assert_eq!(ramps(1, [1.0; 3])[0], vec![0], "bảng một mức không chia cho 0");
    }

    #[test]
    fn custom_times_with_transitions_across_midnight() {
        let s = Schedule::Times { evening: 18 * 60, morning: 6 * 60, transition: 30 };
        let at = |h: u32, m: u32| night_amount(s, date(12, 1), (h * 60 + m) as f64, 420);
        assert_eq!(at(12, 0), 0.0);
        assert_eq!(at(18, 0), 0.0);
        assert!((at(18, 15) - 0.5).abs() < 1e-9);
        assert_eq!(at(18, 30), 1.0);
        assert_eq!(at(0, 0), 1.0);
        assert_eq!(at(6, 0), 1.0);
        assert!((at(6, 15) - 0.5).abs() < 1e-9);
        assert_eq!(at(6, 30), 0.0);
        assert_eq!(schedule_text(s, date(12, 1), 420), Some(("18:00".into(), "06:30".into())));
        // Đêm trong cùng một ngày (ca đêm ngủ ngày).
        let day = Schedule::Times { evening: 9 * 60, morning: 15 * 60, transition: 30 };
        assert_eq!(night_amount(day, date(12, 1), 12.0 * 60.0, 0), 1.0);
        assert_eq!(night_amount(day, date(12, 1), 20.0 * 60.0, 0), 0.0);
    }

    #[test]
    fn temperature_follows_enabled_and_schedule() {
        let mut s = Settings { enabled: false, night: 4000, schedule: Schedule::Always };
        assert_eq!(temperature_at(&s, date(1, 1), 600.0, 0), 6500.0);
        s.enabled = true;
        assert_eq!(temperature_at(&s, date(1, 1), 600.0, 0), 4000.0);
        s.schedule = Schedule::Times { evening: 18 * 60, morning: 6 * 60, transition: 30 };
        assert_eq!(temperature_at(&s, date(1, 1), 600.0, 0), 6500.0);
        assert_eq!(temperature_at(&s, date(1, 1), 18.0 * 60.0 + 15.0, 0), 5250.0);
        assert_eq!(schedule_text(Schedule::Always, date(1, 1), 0), None);
    }

    #[test]
    fn sunrise_and_sunset_in_vietnam_and_the_arctic() {
        // Hà Nội ngày 1/12: mặt trời mọc khoảng 6:20, lặn khoảng 17:15 (giờ Việt Nam, UTC+7).
        let SunDay::Normal { rise, set } = sun_day(date(12, 1), 21.03, 105.85, 420) else { panic!() };
        assert!((rise - (6.0 * 60.0 + 20.0)).abs() < 12.0, "mọc {rise}");
        assert!((set - (17.0 * 60.0 + 15.0)).abs() < 12.0, "lặn {set}");
        // TP.HCM ngày 21/6: mọc khoảng 5:30, lặn khoảng 18:15.
        let SunDay::Normal { rise, set } = sun_day(date(6, 21), 10.82, 106.63, 420) else { panic!() };
        assert!((rise - 330.0).abs() < 12.0 && (set - 1095.0).abs() < 12.0, "{rise} {set}");
        assert_eq!(sun_day(date(6, 21), 78.2, 15.6, 60), SunDay::AlwaysUp);
        assert_eq!(sun_day(date(12, 21), 78.2, 15.6, 60), SunDay::AlwaysDown);
        let sun = Schedule::Sun { lat: 78.2, lon: 15.6, transition: 30 };
        assert_eq!(night_amount(sun, date(6, 21), 0.0, 60), 0.0);
        assert_eq!(night_amount(sun, date(12, 21), 720.0, 60), 1.0);
        // Hà Nội: trưa là ngày, nửa đêm là đêm; đêm kết thúc đúng lúc mặt trời mọc.
        let hn = Schedule::Sun { lat: 21.03, lon: 105.85, transition: 30 };
        assert_eq!(night_amount(hn, date(12, 1), 720.0, 420), 0.0);
        assert_eq!(night_amount(hn, date(12, 1), 0.0, 420), 1.0);
        let (from, until) = schedule_text(hn, date(12, 1), 420).unwrap();
        assert!(from.starts_with("17:") && until.starts_with("06:"), "{from} {until}");
    }

    #[test]
    fn reads_kde_settings_and_saved_choice() {
        let kde = Kde::parse("[NightColor]\nActive=true\nMode=Constant\nNightTemperature=6000\n\n[Plugins]\nx=1\n");
        assert_eq!(kde, Kde { active: Some(true), night: Some(6000), schedule: Some(Schedule::Always), location: None });
        let kde = Kde::parse("[NightColor]\nMode=Timings\nEveningBeginFixed=2130\nMorningBeginFixed=0545\nTransitionTime=10\n");
        assert_eq!(kde.schedule, Some(Schedule::Times { evening: 21 * 60 + 30, morning: 5 * 60 + 45, transition: 10 }));
        assert_eq!(kde.active, None);
        let kde = Kde::parse("[NightColor]\nLatitudeAuto=21.03\nLongitudeAuto=105.85\n");
        assert_eq!(kde.schedule, Some(Schedule::Sun { lat: 21.03, lon: 105.85, transition: 30 }), "mặc định là Automatic");
        assert_eq!(kde.location, Some((21.03, 105.85)));
        let kde = Kde::parse("[NightColor]\nMode=Location\n");
        assert_eq!(kde.schedule, Some(Schedule::Times { evening: 1080, morning: 360, transition: 30 }), "chưa có toạ độ");
        assert_eq!(Kde::parse(""), Kde::default(), "chưa từng đặt Night Light trong KDE");

        let saved = Saved::parse("enabled=true\ntemperature=99999\n");
        assert_eq!(saved, Saved { enabled: Some(true), night: Some(NEUTRAL) });
        let s = resolve(saved, None, Kde { active: Some(false), night: Some(3000), ..Default::default() });
        assert_eq!(s, Settings { enabled: true, night: NEUTRAL, schedule: Schedule::Always });
        let s = resolve(Saved::default(), Schedule::parse("19:00-06:30", None), Kde { active: Some(true), ..Default::default() });
        assert_eq!(s, Settings { enabled: true, night: DEFAULT_NIGHT, schedule: Schedule::Times { evening: 1140, morning: 390, transition: 30 } });
        assert_eq!(Saved::parse(&Saved::format(&s)), Saved { enabled: Some(true), night: Some(DEFAULT_NIGHT) });
        assert_eq!(Schedule::parse("sun", None), None, "chưa biết toạ độ");
        assert_eq!(Schedule::parse("always", None), Some(Schedule::Always));
        assert_eq!(Schedule::parse("25:00-06:00", None), None);
    }
}
