//! Danh sách ứng dụng cho menu ứng dụng: một file `.desktop` (chuẩn freedesktop) thành `App`, tên và
//! biểu tượng theo app_id của cửa sổ, tìm mờ kiểu fzf không cần dấu, xếp app hay mở lên trước. Đọc
//! file trên máy ở `services::apps`.
//!
//! Tìm mờ bằng `nucleo-matcher` (của Helix): cùng cách chấm điểm của fzf (khớp đầu từ, chữ liền
//! nhau được cộng điểm) và cùng cú pháp (`^đầu`, `cuối$`, `'đúng-chữ`, `!loại-trừ`, nhiều từ cách
//! nhau bằng dấu cách thì phải khớp hết), chạy ngay trong bar, không gọi chương trình ngoài.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use platform::desktop_entry::{DESKTOP, ShowRules, split_list, strip_field_codes};
use platform::keyfile;

/// Một ứng dụng.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    /// Mã của file .desktop, ví dụ `org.kde.konsole.desktop`.
    pub id: String,
    pub name: String,
    /// Loại app ("Terminal Emulator"), hoặc mô tả ngắn.
    pub generic: String,
    pub comment: String,
    pub keywords: Vec<String>,
    /// Tên biểu tượng trong theme, hoặc đường dẫn tới ảnh.
    pub icon: String,
    pub exec: String,
    /// App dòng lệnh, cần mở trong terminal.
    pub terminal: bool,
    /// `StartupWMClass`: app_id / lớp cửa sổ app dùng, khi khác tên file .desktop.
    pub wm_class: String,
}

impl App {
    /// Dòng phụ dưới tên: loại app, không có thì mô tả.
    pub fn subtitle(&self) -> &str {
        if self.generic.is_empty() || self.generic == self.name { &self.comment } else { &self.generic }
    }
}

/// Đọc một file .desktop thành `App`; app ẩn, không phải ứng dụng, hoặc dành cho desktop khác thì
/// `None`. `langs`: ngôn ngữ ưu tiên cho tên (`Name[vi]`…).
pub fn parse(id: &str, text: &str, langs: &[String]) -> Option<App> {
    let mut app = App { id: id.to_string(), ..Default::default() };
    // Giá trị theo ngôn ngữ: (độ ưu tiên, giá trị); 0 là cao nhất, usize::MAX là bản không dịch.
    let mut best: HashMap<&str, (usize, String)> = HashMap::new();
    let (mut kind, mut hidden, mut show) = (None, false, ShowRules::default());
    for e in keyfile::entries(text).filter(|e| e.group == "Desktop Entry") {
        let (key, lang, v) = (e.key, e.locale, e.value);
        match key {
            "Name" | "GenericName" | "Comment" | "Keywords" => {
                let rank = match lang {
                    None => usize::MAX,
                    Some(l) => match langs.iter().position(|x| x == l) {
                        Some(i) => i,
                        None => continue,
                    },
                };
                if best.get(key).is_none_or(|(r, _)| rank < *r) {
                    best.insert(key, (rank, v.to_string()));
                }
            }
            _ if lang.is_some() => {}
            "Type" => kind = Some(v.to_string()),
            "Exec" => app.exec = v.to_string(),
            "Icon" => app.icon = v.to_string(),
            "Terminal" => app.terminal = v == "true",
            "StartupWMClass" => app.wm_class = v.to_string(),
            "NoDisplay" | "Hidden" => hidden |= v == "true",
            k => {
                show.take(k, v);
            }
        }
    }
    let get = |k: &str| best.get(k).map(|(_, v)| v.clone()).unwrap_or_default();
    app.name = get("Name");
    app.generic = get("GenericName");
    app.comment = get("Comment");
    app.keywords = split_list(&get("Keywords"));
    let shown = kind.as_deref() == Some("Application")
        && !hidden
        && !app.name.is_empty()
        && !app.exec.is_empty()
        && show.allows(DESKTOP, platform::path::program_exists);
    shown.then_some(app)
}

/// Các tên nhận dạng cửa sổ của app, gửi kèm lệnh mở để compositor tìm cửa sổ đang có của nó: tên
/// file .desktop (`slack`, `org.telegram.desktop`), `StartupWMClass`, tên chương trình trong `Exec`
/// (bỏ `env`, biến môi trường đặt trước lệnh và đường dẫn). Không trùng nhau, giữ thứ tự.
pub fn app_ids(app: &App) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut add = |s: &str| {
        let s = s.trim();
        if !s.is_empty() && !ids.iter().any(|i| i.eq_ignore_ascii_case(s)) {
            ids.push(s.to_string());
        }
    };
    add(app.id.strip_suffix(".desktop").unwrap_or(&app.id));
    add(&app.wm_class);
    let program = app
        .exec
        .split_whitespace()
        .find(|w| *w != "env" && !w.contains('=') && !w.starts_with('-'))
        .map(|w| w.trim_matches('"').rsplit('/').next().unwrap_or(w));
    if let Some(p) = program {
        add(p);
    }
    ids
}

/// Bảng tra tên app theo mã (mã file .desktop bỏ đuôi, ví dụ `org.kde.dolphin` → "Dolphin").
pub fn name_map(apps: &[App]) -> HashMap<String, String> {
    apps.iter().map(|a| (a.id.trim_end_matches(".desktop").to_string(), a.name.clone())).collect()
}

/// Tên biểu tượng (`Icon=`) theo mã app: tên file .desktop và `StartupWMClass`, viết thường.
pub fn icon_map(apps: &[App]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for a in apps.iter().filter(|a| !a.icon.is_empty()) {
        for key in [a.id.trim_end_matches(".desktop"), a.wm_class.as_str()] {
            if !key.is_empty() {
                map.entry(key.to_lowercase()).or_insert_with(|| a.icon.clone());
            }
        }
    }
    map
}

/// Tên biểu tượng cho cửa sổ có `app_id` (xem `icon_map`): cùng mã (không phân biệt hoa thường),
/// không có thì cùng đoạn cuối (`dolphin` ↔ `org.kde.dolphin`).
pub fn icon_for<'a>(app_id: &str, icons: &'a HashMap<String, String>) -> Option<&'a str> {
    if app_id.is_empty() {
        return None;
    }
    let lower = app_id.to_lowercase();
    if let Some(i) = icons.get(&lower) {
        return Some(i);
    }
    let tail = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();
    let mut same_tail: Vec<(&String, &String)> = icons.iter().filter(|(k, _)| tail(k) == tail(&lower)).collect();
    same_tail.sort();
    same_tail.first().map(|(_, i)| i.as_str())
}

/// Tên để hiện cho cửa sổ có `app_id`: tên trong file .desktop cùng mã (không phân biệt hoa thường,
/// hoặc cùng đoạn cuối: `dolphin` ↔ `org.kde.dolphin`); không có thì đoạn cuối của `app_id`, viết
/// hoa chữ đầu.
pub fn app_display_name(app_id: &str, names: &HashMap<String, String>) -> String {
    if app_id.is_empty() {
        return "Window".into();
    }
    if let Some(n) = names.get(app_id) {
        return n.clone();
    }
    let lower = app_id.to_lowercase();
    let tail = |s: &str| s.rsplit('.').next().unwrap_or(s).to_lowercase();
    let found = names.iter().find(|(id, _)| id.to_lowercase() == lower).or_else(|| {
        let mut same_tail: Vec<_> = names.iter().filter(|(id, _)| tail(id) == tail(&lower)).collect();
        same_tail.sort();
        same_tail.into_iter().next()
    });
    if let Some((_, n)) = found {
        return n.clone();
    }
    let t = app_id.rsplit('.').next().unwrap_or(app_id);
    let mut chars = t.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Chữ thường, bỏ dấu (tiếng Việt và các dấu Latin hay gặp), để "trinh duyet" tìm ra "Trình duyệt".
pub fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' | 'ä' | 'å' => 'a',
            'đ' => 'd',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'û' | 'ü' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'ÿ' => 'y',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

/// Chỉ số các app khớp `query`, xếp: điểm khớp cao trước, rồi hay mở trước, rồi theo tên. Từ khoá
/// rỗng thì mọi app, hay mở trước.
///
/// Điểm của một app là điểm cao nhất trong: tên (×3), tên chương trình (×2, gõ "konsole" ra app có
/// tên hiện là "Terminal"…), loại app + mô tả + từ khoá (×1).
pub fn search(apps: &[App], query: &str, counts: &HashMap<String, u32>) -> Vec<usize> {
    let pattern = Pattern::parse(&fold(query.trim()), CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut hits: Vec<(u32, u32, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let mut score = |text: &str, weight: u32| pattern.score(Utf32Str::new(text, &mut buf), &mut matcher).map(|s| s * weight);
            let prog = strip_field_codes(&a.exec).split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_lowercase();
            let rest = [fold(&a.generic), fold(&a.comment), a.keywords.iter().map(|k| fold(k)).collect::<Vec<_>>().join(" ")].join(" ");
            let best = [score(&fold(&a.name), 3), score(&prog, 2), score(&rest, 1)].into_iter().flatten().max()?;
            Some((best, counts.get(&a.id).copied().unwrap_or(0), i))
        })
        .collect();
    // `apps` đã xếp theo tên, nên chỉ số nhỏ hơn là tên đứng trước.
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, _, i)| i).collect()
}

/// Vài app mẫu cho ảnh xem trước (`bar --preview-launcher`).
pub fn sample_apps() -> Vec<App> {
    let app = |id: &str, name: &str, generic: &str, icon: &str| App {
        id: id.into(),
        name: name.into(),
        generic: generic.into(),
        icon: icon.into(),
        exec: id.trim_end_matches(".desktop").into(),
        ..Default::default()
    };
    vec![
        app("org.kde.konsole.desktop", "Konsole", "Trình giả lập terminal", "utilities-terminal"),
        app("firefox.desktop", "Firefox", "Trình duyệt web", "firefox"),
        app("org.kde.dolphin.desktop", "Dolphin", "Quản lý tệp", "system-file-manager"),
        app("org.kde.kate.desktop", "Kate", "Trình soạn thảo văn bản", "accessories-text-editor"),
        app("steam.desktop", "Steam", "Kho trò chơi", "steam"),
        app("telegram.desktop", "Telegram", "Nhắn tin", "telegram"),
        app("org.kde.systemsettings.desktop", "Thiết lập hệ thống", "Cài đặt", "preferences-system"),
        app("org.kde.spectacle.desktop", "Spectacle", "Chụp màn hình", "spectacle"),
        app("vlc.desktop", "VLC", "Trình phát đa phương tiện", "vlc"),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_lookup_by_app_id() {
        let app = |id: &str, icon: &str, wm: &str| App { id: id.into(), icon: icon.into(), wm_class: wm.into(), ..Default::default() };
        let map = icon_map(&[
            app("brave-browser.desktop", "brave-desktop", "brave-browser"),
            app("org.kde.konsole.desktop", "utilities-terminal", "konsole"),
            app("org.telegram.desktop.desktop", "org.telegram.desktop", "TelegramDesktop"),
            app("jetbrains-idea-1234.desktop", "/opt/idea/bin/idea.svg", "jetbrains-idea"),
            app("noicon.desktop", "", ""),
        ]);
        assert_eq!(icon_for("brave-browser", &map), Some("brave-desktop"));
        assert_eq!(icon_for("org.kde.konsole", &map), Some("utilities-terminal"));
        assert_eq!(icon_for("konsole", &map), Some("utilities-terminal"), "theo StartupWMClass");
        assert_eq!(icon_for("TelegramDesktop", &map), Some("org.telegram.desktop"));
        assert_eq!(icon_for("jetbrains-idea", &map), Some("/opt/idea/bin/idea.svg"));
        assert_eq!(icon_for("org.gnome.Konsole", &map), Some("utilities-terminal"), "cùng đoạn cuối");
        assert_eq!(icon_for("noicon", &map), None);
        assert_eq!(icon_for("", &map), None);
    }

    #[test]
    fn app_ids_from_desktop_entry() {
        let app = App {
            id: "slack.desktop".into(),
            exec: "/home/u/.local/bin/slack-ime --password-store=kwallet6 -s %U".into(),
            wm_class: "Slack".into(),
            ..Default::default()
        };
        assert_eq!(app_ids(&app), vec!["slack".to_string(), "slack-ime".to_string()], "Slack trùng slack, bỏ");
        let app = App { id: "org.telegram.desktop.desktop".into(), exec: "env QT_QPA_PLATFORM=wayland Telegram -- %u".into(), ..Default::default() };
        assert_eq!(app_ids(&app), vec!["org.telegram.desktop".to_string(), "Telegram".to_string()]);
        assert!(app_ids(&App::default()).is_empty());
    }

    use super::*;

    fn langs() -> Vec<String> {
        vec!["vi_VN".into(), "vi".into()]
    }

    #[test]
    fn parses_localized_entries_and_hides_what_should_be_hidden() {
        let text = "[Desktop Entry]\nType=Application\nName=Terminal\nName[vi]=Thiết bị đầu cuối\nName[fr]=Terminal FR\n\
                    GenericName=Terminal Emulator\nGenericName[vi_VN]=Trình giả lập terminal\nIcon=utilities-terminal\n\
                    Exec=konsole %U\nKeywords=shell;prompt;\n[Desktop Action NewWindow]\nName=Cửa sổ mới\nExec=konsole --new\n";
        let a = parse("org.kde.konsole.desktop", text, &langs()).unwrap();
        assert_eq!(a.name, "Thiết bị đầu cuối", "Name[vi] khi không có Name[vi_VN]");
        assert_eq!(a.generic, "Trình giả lập terminal", "vi_VN ưu tiên hơn vi");
        assert_eq!(a.exec, "konsole %U", "không lấy Exec của Desktop Action");
        assert_eq!(a.keywords, ["shell", "prompt"]);
        assert_eq!(strip_field_codes(&a.exec), "konsole");
        let hidden = |extra: &str| parse("x.desktop", &format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\n{extra}\n"), &langs());
        assert!(hidden("").is_some());
        assert!(hidden("NoDisplay=true").is_none());
        assert!(hidden("Hidden=true").is_none());
        assert!(hidden("OnlyShowIn=KDE;").is_none());
        assert!(hidden("OnlyShowIn=KDE;linux-distro;").is_some());
        assert!(hidden("NotShowIn=linux-distro;").is_none());
        assert!(hidden("TryExec=khong-co-chuong-trinh-nay").is_none());
        assert!(parse("x.desktop", "[Desktop Entry]\nType=Link\nName=X\nExec=x\n", &langs()).is_none());
        assert_eq!(strip_field_codes("app --x 50%% %F"), "app --x 50%");
    }

    #[test]
    fn search_ignores_diacritics_and_prefers_better_and_frequent_matches() {
        let apps = load_sorted(sample_apps());
        let names = |idx: Vec<usize>| idx.into_iter().map(|i| apps[i].name.clone()).collect::<Vec<_>>();
        let none = HashMap::new();
        // Không dấu vẫn ra; khớp đầu tên trước, khớp loại app sau.
        assert_eq!(names(search(&apps, "thiet lap", &none)), ["Thiết lập hệ thống"]);
        assert_eq!(names(search(&apps, "TRINH", &none))[..3].to_vec(), ["Firefox", "Kate", "Konsole"], "khớp loại app, theo tên");
        assert_eq!(names(search(&apps, "ko", &none))[0], "Konsole");
        assert!(search(&apps, "khongcogi", &none).is_empty());
        // Hay mở thì lên trước khi mức khớp như nhau.
        let counts = HashMap::from([("vlc.desktop".to_string(), 5)]);
        assert_eq!(names(search(&apps, "", &counts))[0], "VLC");
        assert_eq!(names(search(&apps, "", &none))[0], "Dolphin", "không ai mở thì theo tên");
        assert_eq!(fold("Đường Trình duyệt"), "duong trinh duyet");
    }

    #[test]
    fn fuzzy_search_like_fzf() {
        let apps = load_sorted(sample_apps());
        let first = |q: &str| search(&apps, q, &HashMap::new()).first().map(|&i| apps[i].name.clone());
        // Gõ tắt và gõ thiếu chữ vẫn ra.
        assert_eq!(first("ffx").as_deref(), Some("Firefox"));
        assert_eq!(first("tlht").as_deref(), Some("Thiết lập hệ thống"));
        assert_eq!(first("kosole").as_deref(), Some("Konsole"));
        assert_eq!(first("dlphn").as_deref(), Some("Dolphin"));
        // Cú pháp của fzf: ^ khớp đầu, ' khớp đúng chữ, ! loại trừ, nhiều từ thì khớp hết.
        assert_eq!(first("^spec").as_deref(), Some("Spectacle"));
        let names = |q: &str| search(&apps, q, &HashMap::new()).into_iter().map(|i| apps[i].name.clone()).collect::<Vec<_>>();
        assert!(names("'web").iter().all(|n| n == "Firefox"), "{:?}", names("'web"));
        assert!(!names("trinh !web").contains(&"Firefox".to_string()));
        assert_eq!(names("trinh van"), ["Kate"], "\"Trình soạn thảo văn bản\"");
        // Tên khớp được ưu tiên hơn mô tả khớp.
        assert_eq!(first("te").as_deref(), Some("Telegram"));
    }

    #[test]
    fn window_names_come_from_desktop_files() {
        let names = name_map(&sample_apps());
        assert_eq!(app_display_name("org.kde.dolphin", &names), "Dolphin");
        assert_eq!(app_display_name("dolphin", &names), "Dolphin", "cùng đoạn cuối");
        assert_eq!(app_display_name("Firefox", &names), "Firefox", "không phân biệt hoa thường");
        assert_eq!(app_display_name("com.example.my-app", &names), "My-app", "không có .desktop");
        assert_eq!(app_display_name("", &names), "Window");
    }

    fn load_sorted(mut apps: Vec<App>) -> Vec<App> {
        apps.sort_by_key(|a| fold(&a.name));
        apps
    }
}
