//! Danh sách ứng dụng cho menu ứng dụng: đọc các file `.desktop` (chuẩn freedesktop) trong
//! `~/.local/share/applications` và `/usr/share/applications`, tìm mờ kiểu fzf không cần dấu, xếp
//! app hay mở lên trước.
//!
//! Tìm mờ bằng `nucleo-matcher` (của Helix): cùng cách chấm điểm của fzf (khớp đầu từ, chữ liền
//! nhau được cộng điểm) và cùng cú pháp (`^đầu`, `cuối$`, `'đúng-chữ`, `!loại-trừ`, nhiều từ cách
//! nhau bằng dấu cách thì phải khớp hết), chạy ngay trong bar, không gọi chương trình ngoài.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Tên desktop của phiên, cho `OnlyShowIn` / `NotShowIn`.
const DESKTOP: &str = "linux-distro";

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
    let (mut kind, mut hidden, mut try_exec) = (None, false, None);
    let (mut only, mut not) = (None::<Vec<String>>, Vec::new());
    let list = |v: &str| v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let (key, lang) = match k.split_once('[') {
            Some((key, rest)) => (key, Some(rest.trim_end_matches(']'))),
            None => (k, None),
        };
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
            "OnlyShowIn" => only = Some(list(v)),
            "NotShowIn" => not = list(v),
            "TryExec" => try_exec = Some(v.to_string()),
            _ => {}
        }
    }
    let get = |k: &str| best.get(k).map(|(_, v)| v.clone()).unwrap_or_default();
    app.name = get("Name");
    app.generic = get("GenericName");
    app.comment = get("Comment");
    app.keywords = list(&get("Keywords"));
    let shown = kind.as_deref() == Some("Application")
        && !hidden
        && !app.name.is_empty()
        && !app.exec.is_empty()
        && only.is_none_or(|l| l.iter().any(|d| d == DESKTOP))
        && !not.iter().any(|d| d == DESKTOP)
        && try_exec.is_none_or(|t| program_exists(&t));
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

/// Có chương trình `name` (đường dẫn tuyệt đối, hoặc tên tìm trong PATH).
fn program_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Các thư mục `applications`, ưu tiên trước: của người dùng, rồi của hệ thống.
fn app_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let data = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter().chain(data.split(':').filter(|d| !d.is_empty()).map(PathBuf::from)).map(|d| d.join("applications")).collect()
}

/// Đọc mọi app trong `dirs` (cả thư mục con: `kde/x.desktop` có mã `kde-x.desktop`). File cùng mã ở
/// thư mục đứng trước che file ở thư mục sau, kể cả khi nó ẩn app đi.
pub fn load_from(dirs: &[PathBuf], langs: &[String]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect_files(dir, dir, &mut files);
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(app) = std::fs::read_to_string(&path).ok().and_then(|t| parse(&id, &t, langs)) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| fold(&a.name));
    apps
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('/', "-");
            out.push((rel, path));
        }
    }
}

/// Mọi app của máy, tên tiếng Anh (giao diện DE dùng tiếng Anh).
pub fn load_all() -> Vec<App> {
    load_from(&app_dirs(), &[])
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

/// Lệnh để chạy qua `sh -c`: bỏ các mã `%f %u %i %c %k…` (mở app không kèm file), `%%` thành `%`.
pub fn command(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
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
            let prog = command(&a.exec).split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_lowercase();
            let rest = [fold(&a.generic), fold(&a.comment), a.keywords.iter().map(|k| fold(k)).collect::<Vec<_>>().join(" ")].join(" ");
            let best = [score(&fold(&a.name), 3), score(&prog, 2), score(&rest, 1)].into_iter().flatten().max()?;
            Some((best, counts.get(&a.id).copied().unwrap_or(0), i))
        })
        .collect();
    // `apps` đã xếp theo tên, nên chỉ số nhỏ hơn là tên đứng trước.
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, _, i)| i).collect()
}

/// File ghi số lần mở từng app.
fn counts_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("linux-distro/launcher-counts"))
}

/// Số lần mở từng app (mỗi dòng `mã<TAB>số`).
pub fn load_counts() -> HashMap<String, u32> {
    let text = counts_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (id, n) = l.split_once('\t')?;
            Some((id.to_string(), n.trim().parse().ok()?))
        })
        .collect()
}

pub fn save_counts(counts: &HashMap<String, u32>) {
    let Some(path) = counts_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut lines: Vec<String> = counts.iter().map(|(id, n)| format!("{id}\t{n}")).collect();
    lines.sort();
    let _ = std::fs::write(path, lines.join("\n") + "\n");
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
        assert_eq!(command(&a.exec), "konsole");
        let hidden = |extra: &str| parse("x.desktop", &format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\n{extra}\n"), &langs());
        assert!(hidden("").is_some());
        assert!(hidden("NoDisplay=true").is_none());
        assert!(hidden("Hidden=true").is_none());
        assert!(hidden("OnlyShowIn=KDE;").is_none());
        assert!(hidden("OnlyShowIn=KDE;linux-distro;").is_some());
        assert!(hidden("NotShowIn=linux-distro;").is_none());
        assert!(hidden("TryExec=khong-co-chuong-trinh-nay").is_none());
        assert!(parse("x.desktop", "[Desktop Entry]\nType=Link\nName=X\nExec=x\n", &langs()).is_none());
        assert_eq!(command("app --x 50%% %F"), "app --x 50%");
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

    #[test]
    fn user_files_override_system_ones_and_subdirs_get_prefixed_ids() {
        let base = std::env::temp_dir().join(format!("apps-test-{}", std::process::id()));
        let (user, system) = (base.join("user"), base.join("system"));
        std::fs::create_dir_all(user.join("kde")).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let entry = |name: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n");
        std::fs::write(system.join("a.desktop"), entry("A hệ thống")).unwrap();
        std::fs::write(system.join("b.desktop"), entry("B")).unwrap();
        std::fs::write(user.join("a.desktop"), entry("A của tôi")).unwrap();
        std::fs::write(user.join("kde/c.desktop"), entry("C")).unwrap();
        std::fs::write(user.join("b.desktop"), entry("B") + "NoDisplay=true\n").unwrap();
        let apps = load_from(&[user, system], &langs());
        let got: Vec<(&str, &str)> = apps.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        assert_eq!(got, [("a.desktop", "A của tôi"), ("kde-c.desktop", "C")], "b bị người dùng ẩn");
        let _ = std::fs::remove_dir_all(&base);
    }
}
