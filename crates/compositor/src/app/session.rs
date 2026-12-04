#![cfg(target_os = "linux")]
//! Những gì chạy khi vào phiên: app X11 (xwayland-satellite), app tự khởi động, trình hiện thông
//! báo, thiết lập chữ chung cho TRE và mọi app.

use crate::domain::font_settings::{self, FontSettings, Subpixels};
use crate::ports::ProcessLauncher;

pub fn spawn(launcher: &mut dyn ProcessLauncher, cmd: &std::path::Path, args: &[&str]) {
    if let Err(e) = launcher.spawn(std::process::Command::new(cmd).args(args)) {
        eprintln!("Không chạy được {}: {e}", cmd.display());
    }
}

/// App X11 chạy qua xwayland-satellite (nếu máy có cài), trên một số DISPLAY còn trống. Trả về
/// tiến trình của nó: mọi cửa sổ X11 tới compositor qua kết nối Wayland của tiến trình này.
pub fn start_xwayland_satellite(launcher: &mut dyn ProcessLauncher) -> Option<u32> {
    let Some(bin) = platform::path::find_in_path("xwayland-satellite") else {
        // Không để app X11 lọt sang X server của desktop bên ngoài (khi chạy lồng).
        unsafe { std::env::remove_var("DISPLAY") };
        eprintln!("Không có xwayland-satellite: app X11 sẽ không chạy được.");
        return None;
    };
    let free = |n: &u32| {
        !std::path::Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
            && !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists()
    };
    let n = (1..64).find(free).unwrap_or(1);
    let display = format!(":{n}");
    match launcher.spawn(std::process::Command::new(&bin).arg(&display)) {
        Ok(pid) => {
            // An toàn: chương trình vẫn chỉ có một luồng.
            unsafe { std::env::set_var("DISPLAY", &display) };
            Some(pid)
        }
        Err(e) => {
            eprintln!("Không chạy được xwayland-satellite: {e}");
            None
        }
    }
}

/// App tự khởi động khi vào phiên:
///
/// - theo chuẩn freedesktop (`~/.config/autostart`, `/etc/xdg/autostart`), bỏ mục dành riêng cho
///   desktop khác (`OnlyShowIn=KDE`…), ví dụ khay cập nhật của CachyOS, KDE Connect;
/// - bộ gõ fcitx5 (trừ khi người dùng tắt mục tự khởi động của nó): compositor tự mở, và nếu một
///   phiên khác của cùng người dùng đang giữ fcitx5 (Plasma ở VT khác) thì bảo bản đó thoát trước;
/// - trình hiện thông báo mako, nếu máy có (xem `start_notifications`);
/// - các lệnh trong `~/.config/tre/autostart`, mỗi dòng một lệnh.
///
/// Trước đó, thiết lập chữ của phiên được chép sang gsettings và Xft cho app GTK, Chromium,
/// Electron, X11 (`sync_text_settings`).
pub fn autostart(launcher: &mut dyn ProcessLauncher, text: Option<&FontSettings>) {
    let sh = std::path::Path::new("sh");
    if let Some(settings) = text {
        sync_text_settings(settings, |cmd| spawn(launcher, sh, &["-c", cmd]));
    }
    let mut want_fcitx = platform::path::find_in_path("fcitx5").is_some();
    for (name, entry) in crate::domain::apps::collect(&crate::domain::apps::autostart_dirs()) {
        let run = entry.should_run(platform::desktop_entry::DESKTOP, platform::path::program_exists);
        if entry.program() == "fcitx5" {
            want_fcitx &= run;
        } else if run {
            eprintln!("Tự khởi động: {name}");
            spawn(launcher, sh, &["-c", &entry.command()]);
        }
    }
    if want_fcitx {
        spawn(launcher, sh, &["-c", "fcitx5-remote -e >/dev/null 2>&1; sleep 0.5; exec fcitx5 -d -r"]);
    }
    start_notifications(launcher);
    let text = platform::xdg::app_config_dir().and_then(|d| std::fs::read_to_string(d.join("autostart")).ok());
    for line in text.iter().flat_map(|t| t.lines()).map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        spawn(launcher, sh, &["-c", line]);
    }
}

/// Cấu hình mako kèm theo distro (packaging/mako.conf), dùng khi người dùng chưa có cấu hình riêng.
const MAKO_CONFIG: &str = "/usr/share/tre/mako.conf";

/// Mở trình hiện thông báo mako (nếu máy có). Thiếu trình hiện thông báo, app hiện thông báo qua
/// D-Bus (Slack khi có tin nhắn mới…) phải chờ 25 giây rồi mới bỏ cuộc, vì file dịch vụ của Plasma
/// chờ plasmashell, mà ngoài Plasma thì không có plasmashell; trong lúc chờ app đứng hình.
fn start_notifications(launcher: &mut dyn ProcessLauncher) {
    if platform::path::find_in_path("mako").is_none() {
        eprintln!("Không có mako: app hiện thông báo sẽ bị treo 25 giây mỗi lần (cài: sudo pacman -S mako).");
        return;
    }
    let own = platform::xdg::config_home().is_some_and(|c| c.join("mako/config").is_file());
    let mut args: Vec<&str> = Vec::new();
    if !own && std::path::Path::new(MAKO_CONFIG).is_file() {
        args.extend(["--config", MAKO_CONFIG]);
    }
    spawn(launcher, std::path::Path::new("mako"), &args);
}

/// Quyết định thiết lập chữ của phiên (xem `domain::font_settings`): của KDE, KDE chưa đặt thì theo
/// màn hình `screen`. Gọi một lần lúc vào phiên, khi chương trình còn một luồng và trước khi mở thanh
/// bar, vì nó đặt biến môi trường cho mọi chương trình mở sau đó:
///
/// - `TRE_TEXT_AA` cho chữ của TRE, nếu `tre_text` (cả màn hình đăng nhập);
/// - còn lại chỉ trong phiên của người dùng (`session`): `FREETYPE_PROPERTIES` (làm dày nét chữ của
///   app) và tệp fontconfig của TRE. Biến người dùng đã tự đặt thì giữ nguyên.
pub fn apply_text_settings(screen: Subpixels, tre_text: bool, session: bool) -> FontSettings {
    let kde = platform::xdg::kdeglobals().and_then(|p| std::fs::read_to_string(p).ok());
    let settings = FontSettings::effective(kde.as_deref(), screen);
    eprintln!(
        "Chữ: khử răng cưa {} {} (theo {}).",
        settings.antialiasing,
        settings.rgba_order,
        if kde.as_deref().and_then(FontSettings::from_kdeglobals).is_some() { "KDE" } else { "màn hình" }
    );
    // An toàn: lúc này chương trình mới chạy một luồng (xem app/mod.rs).
    if tre_text
        && std::env::var_os(textrender::AA_ENV).is_none()
        && let Some(value) = settings.text_aa_env()
    {
        unsafe { std::env::set_var(textrender::AA_ENV, value) };
    }
    if session {
        if std::env::var_os(font_settings::FREETYPE_ENV).is_none() {
            unsafe { std::env::set_var(font_settings::FREETYPE_ENV, font_settings::FREETYPE_DEFAULT) };
        }
        write_fontconfig(&settings);
    }
    settings
}

/// Ghi tệp fontconfig của TRE (`~/.config/fontconfig/conf.d/90-tre-text.conf`), chỉ khi nội dung đổi:
/// thời điểm sửa của thư mục cấu hình fontconfig làm bộ đệm font của TRE tìm lại font (`ui_kit::fontconfig`).
fn write_fontconfig(settings: &FontSettings) {
    let Some(dir) = platform::xdg::config_home().map(|c| c.join("fontconfig/conf.d")) else { return };
    let path = dir.join(font_settings::FONTCONFIG_FILE);
    let content = settings.fontconfig_conf();
    if std::fs::read_to_string(&path).is_ok_and(|old| old == content) {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, content)) {
        eprintln!("Không ghi được {}: {e}", path.display());
    }
}

/// Chép thiết lập chữ của phiên sang gsettings và Xft (gọi sau khi xwayland-satellite đã chạy,
/// `DISPLAY` đã đặt).
fn sync_text_settings(settings: &FontSettings, mut spawn: impl FnMut(&str)) {
    if platform::path::program_exists("gsettings") {
        spawn(&settings.gsettings_command());
    }
    if platform::path::program_exists("xrdb") && std::env::var_os("DISPLAY").is_some() {
        // Xwayland có thể chưa sẵn sàng ngay: thử lại vài lần.
        let res = settings.xft_resources().replace('\n', "\\n");
        spawn(&format!("for i in 1 2 3 4 5 6 7 8 9 10; do printf '{res}' | xrdb -merge 2>/dev/null && break; sleep 0.5; done"));
    }
}
