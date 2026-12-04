//! Xuất ảnh so sánh các kiểu render chữ với tiếng Việt.
//!
//! ```sh
//! cargo run -p font-lab                         # dùng font có sẵn trên máy
//! cargo run -p font-lab -- --font duong/dan.ttf  # thêm font khác
//! cargo run -p font-lab -- --out thu-muc        # đổi chỗ lưu ảnh (mặc định target/font-lab)
//! ```

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use textrender::{Antialias, Blend, Canvas, Font, Hinting, Rgb, Settings};

struct Preset {
    name: &'static str,
    desc: &'static str,
    settings: Settings,
}

const PRESETS: [Preset; 8] = [
    Preset {
        name: "1. Thô",
        desc: "không hinting · làm tròn vị trí · trộn sRGB",
        settings: Settings {
            hinting: Hinting::None,
            antialias: Antialias::Gray,
            subpixel_positioning: false,
            darken: 0.0,
            blend: Blend::Srgb,
            contrast: 1.0,
        },
    },
    Preset {
        name: "2. Kiểu Linux mặc định",
        desc: "hinting đầy đủ · làm tròn vị trí · trộn sRGB",
        settings: Settings {
            hinting: Hinting::Full,
            antialias: Antialias::Gray,
            subpixel_positioning: false,
            darken: 0.0,
            blend: Blend::Srgb,
            contrast: 1.0,
        },
    },
    Preset {
        name: "3. Kiểu Windows (ClearType)",
        desc: "hinting đầy đủ · điểm con RGB · trộn sRGB",
        settings: Settings {
            hinting: Hinting::Full,
            antialias: Antialias::Lcd,
            subpixel_positioning: false,
            darken: 0.0,
            blend: Blend::Srgb,
            contrast: 1.0,
        },
    },
    Preset {
        name: "4. Kiểu macOS",
        desc: "không hinting · vị trí lẻ 1/4 px · trộn tuyến tính · làm đậm 0.1 px",
        settings: Settings {
            hinting: Hinting::None,
            antialias: Antialias::Gray,
            subpixel_positioning: true,
            darken: 0.1,
            blend: Blend::Linear,
            contrast: 1.0,
        },
    },
    Preset {
        name: "5. Kiểu cũ của distro (tới 0.26)",
        desc: "hinting nhẹ · vị trí lẻ · trộn tuyến tính · làm đậm 0.08 px · tương phản 1.15",
        settings: Settings::CLASSIC,
    },
    Preset {
        name: "6. Điểm con RGB, trộn tuyến tính",
        desc: "hinting nhẹ · điểm con RGB · vị trí lẻ · trộn tuyến tính · tương phản 1.1",
        settings: Settings {
            hinting: Hinting::Light,
            antialias: Antialias::Lcd,
            subpixel_positioning: true,
            darken: 0.0,
            blend: Blend::Linear,
            contrast: 1.1,
        },
    },
    Preset {
        name: "7. Như terminal Zed (mặc định)",
        desc: "hinting của font cho LCD · điểm con RGB · vị trí lẻ 1/4 px · trộn DirectWrite gamma 1.8, tương phản 0.5",
        // Kiểu mặc định của distro: thanh bar, màn khoá, thanh tiêu đề đều dùng thiết lập này.
        settings: Settings::RECOMMENDED,
    },
    Preset {
        name: "8. Như Zed, khử răng cưa xám",
        desc: "như 7 nhưng khử răng cưa xám (TRE_TEXT_AA=gray) · tương phản 1.0",
        settings: Settings::ZED_GRAY,
    },
];

/// Thiết lập cho chữ nhãn trên ảnh (tên kiểu, mô tả), giữ cố định để không lẫn với mẫu.
const LABEL: Settings = Settings {
    hinting: Hinting::Light,
    antialias: Antialias::Gray,
    subpixel_positioning: true,
    darken: 0.0,
    blend: Blend::Linear,
    contrast: 1.0,
};

const VIET: &str = "Tiếng Việt có dấu: Nguyễn Quỳnh, thuở ấy, ước mơ — ữ ỡ ẵ ẫ ặ ệ ộ ợ ự, Đặng Ưỡng";
const CODE: &str = "fn main() { let x = 0x1F; } // Il1| O0 {}[] -> => != <=";
const SHORT: &str = "Nguyễn Ưỡng Ếch Đặng · 0123456789";
const ZOOM_WORD: &str = "Nguyễn";

struct Theme {
    name: &'static str,
    slug: &'static str,
    bg: Rgb,
    fg: Rgb,
    muted: Rgb,
    accent: Rgb,
    line: Rgb,
}

/// Bảng màu Materia Manjaro của Ghostty, bản tối và bản sáng.
const DARK: Theme = Theme {
    name: "nền tối",
    slug: "toi",
    bg: [0x28, 0x28, 0x28],
    fg: [0xed, 0xf0, 0xf5],
    muted: [0xa0, 0xaa, 0xab],
    accent: [0x41, 0xc7, 0x7c],
    line: [0x3a, 0x3a, 0x3a],
};
const LIGHT: Theme = Theme {
    name: "nền sáng",
    slug: "sang",
    bg: [0xfb, 0xfc, 0xfc],
    fg: [0x28, 0x28, 0x28],
    muted: [0x5c, 0x65, 0x66],
    accent: [0x1f, 0x8a, 0x4c],
    line: [0xdc, 0xe0, 0xe2],
};

struct FontEntry {
    name: String,
    slug: String,
    font: Font,
}

fn main() {
    let mut out = PathBuf::from("target/font-lab");
    let mut extra = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out = args.next().map(PathBuf::from).expect("--out cần một thư mục"),
            "--font" => extra.push(args.next().map(PathBuf::from).expect("--font cần đường dẫn file font")),
            "-h" | "--help" => {
                println!("font-lab [--font FILE]... [--out DIR]");
                return;
            }
            other => {
                eprintln!("Không hiểu tham số: {other}");
                std::process::exit(2);
            }
        }
    }

    let fonts = load_fonts(&extra);
    if fonts.is_empty() {
        eprintln!("Không tìm thấy font nào. Truyền một file bằng --font duong/dan.ttf");
        std::process::exit(1);
    }
    std::fs::create_dir_all(&out).expect("tạo thư mục lưu ảnh");

    for f in &fonts {
        for theme in [&DARK, &LIGHT] {
            let path = out.join(format!("{}-{}.png", f.slug, theme.slug));
            save(&sheet(f, theme), &path);
            println!("{}", path.display());
        }
        let path = out.join(format!("{}-phong-to.png", f.slug));
        save(&zoom_sheet(f, &DARK), &path);
        println!("{}", path.display());
    }
}

fn load_fonts(extra: &[PathBuf]) -> Vec<FontEntry> {
    let home = std::env::var("HOME").unwrap_or_default();
    let defaults: Vec<(&str, &str, Vec<PathBuf>)> = vec![
        (
            "RobotoMono Nerd Font Propo",
            "robotomono",
            ["Library/Fonts", ".local/share/fonts", ".fonts"]
                .iter()
                .map(|d| Path::new(&home).join(d).join("RobotoMonoNerdFontPropo-Regular.ttf"))
                .chain([PathBuf::from("/usr/share/fonts/TTF/RobotoMonoNerdFontPropo-Regular.ttf")])
                .collect(),
        ),
        ("SF Pro (font hệ thống macOS)", "sf-pro", vec![PathBuf::from("/System/Library/Fonts/SFNS.ttf")]),
    ];
    let mut fonts = Vec::new();
    for (name, slug, paths) in defaults {
        if let Some(font) = paths.iter().find_map(|p| Font::from_file(p, 0).ok().flatten()) {
            fonts.push(FontEntry { name: name.into(), slug: slug.into(), font });
        }
    }
    for p in extra {
        match Font::from_file(p, 0) {
            Ok(Some(font)) => {
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "font".into());
                fonts.push(FontEntry { slug: stem.to_lowercase().replace(' ', "-"), name: stem, font });
            }
            Ok(None) => eprintln!("Không đọc được font trong {}", p.display()),
            Err(e) => eprintln!("Không mở được {}: {e}", p.display()),
        }
    }
    fonts
}

/// Ảnh so sánh: mỗi kiểu render một khối, gồm tên kiểu và các dòng mẫu ở nhiều cỡ chữ.
fn sheet(f: &FontEntry, t: &Theme) -> Canvas {
    const W: u32 = 1480;
    const PAD: f32 = 28.0;
    const HEADER: f32 = 92.0;
    const BLOCK: f32 = 190.0;
    let lines: [(f32, &str); 5] = [(11.0, VIET), (13.0, VIET), (13.0, CODE), (16.0, VIET), (22.0, SHORT)];

    let h = (HEADER + BLOCK * PRESETS.len() as f32 + PAD) as u32;
    let mut c = Canvas::new(W, h, t.bg);
    let title = format!("Bộ render chữ · {} · {}", f.name, t.name);
    c.draw_text(&f.font, &title, 18.0, PAD, 38.0, t.fg, &LABEL);
    c.draw_text(
        &f.font,
        "Mở ảnh ở tỉ lệ 100% (Cmd+0 trong Preview), không phóng to thu nhỏ, mới thấy đúng khác biệt.",
        13.0,
        PAD,
        64.0,
        t.muted,
        &LABEL,
    );

    for (i, p) in PRESETS.iter().enumerate() {
        let top = HEADER + BLOCK * i as f32;
        c.fill_rect(PAD as i32, top as i32, W - 2 * PAD as u32, 1, t.line);
        let mut y = top + 28.0;
        let name_w = c.draw_text(&f.font, p.name, 14.0, PAD, y, t.accent, &LABEL);
        c.draw_text(&f.font, p.desc, 12.0, PAD + name_w + 16.0, y, t.muted, &LABEL);
        y += 12.0;
        for (size, text) in lines {
            y += size * 1.55;
            c.draw_text(&f.font, text, size, PAD, y.round(), t.fg, &p.settings);
        }
    }
    c
}

/// Ảnh phóng to 8 lần một từ ở cỡ 13 px, để soi từng điểm ảnh của mỗi kiểu.
fn zoom_sheet(f: &FontEntry, t: &Theme) -> Canvas {
    const FACTOR: u32 = 8;
    const CROP_W: u32 = 66;
    const CROP_H: u32 = 22;
    const PAD: i32 = 24;
    const LABEL_H: i32 = 30;
    let panel_h = (CROP_H * FACTOR) as i32;
    let w = (CROP_W * FACTOR) as i32 + PAD * 2;
    let h = 60 + PRESETS.len() as i32 * (LABEL_H + panel_h + 18) + PAD;
    let mut c = Canvas::new(w as u32, h as u32, t.bg);
    let title = format!("“{ZOOM_WORD}” cỡ 13 px, phóng to {FACTOR} lần");
    c.draw_text(&f.font, &title, 16.0, PAD as f32, 36.0, t.fg, &LABEL);

    let mut y = 60;
    for p in &PRESETS {
        c.draw_text(&f.font, p.name, 13.0, PAD as f32, (y + 20) as f32, t.accent, &LABEL);
        y += LABEL_H;
        let mut small = Canvas::new(CROP_W, CROP_H, t.bg);
        small.draw_text(&f.font, ZOOM_WORD, 13.0, 3.0, 16.0, t.fg, &p.settings);
        c.blit(&small.zoom(FACTOR), PAD, y);
        y += panel_h + 18;
    }
    c
}

fn save(c: &Canvas, path: &Path) {
    let file = BufWriter::new(File::create(path).expect("tạo file ảnh"));
    let mut enc = png::Encoder::new(file, c.width, c.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().expect("ghi đầu file PNG");
    w.write_image_data(&c.pixels).expect("ghi dữ liệu PNG");
}
