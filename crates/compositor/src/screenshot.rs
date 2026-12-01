#![cfg(target_os = "linux")]
//! Chụp màn hình cho Spectacle (trình chụp màn hình của KDE).
//!
//! Spectacle trên Wayland chỉ biết hỏi KWin qua D-Bus `org.kde.KWin.ScreenShot2`, nên compositor
//! tự làm dịch vụ đó: cùng tên, cùng đường dẫn, cùng kiểu kết quả như KWin. Spectacle gửi kèm đầu
//! ghi của một ống (pipe); dịch vụ trả lời bằng thông tin ảnh (`type = raw`, cỡ, định dạng
//! `QImage::Format`), rồi ghi điểm ảnh thô vào ống.
//!
//! Một luồng riêng giữ kết nối D-Bus. Mỗi yêu cầu được chuyển sang vòng sự kiện chính (chỉ ở đó
//! mới vẽ được) qua một kênh calloop; vòng chính vẽ cảnh vào một ảnh ẩn, đọc điểm ảnh, gửi lại.
//! Điểm ảnh được ghi vào ống ở một luồng khác nữa: ảnh lớn hơn bộ đệm của ống nhiều, và Spectacle
//! chỉ bắt đầu đọc sau khi nhận được trả lời.
//!
//! Chỉ chạy khi compositor chạy thẳng trên phần cứng: chạy lồng thì desktop bên ngoài lo chụp.

use std::collections::HashMap;
use std::io::Write;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use smithay::output::Output;
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Event, Sender};
use smithay::utils::{Logical, Point, Rectangle};
use zvariant::{OwnedFd, OwnedValue, Str};

use crate::LoopData;
use crate::state::Comp;

/// Tên dịch vụ, đường dẫn và tên interface: đúng như KWin (Spectacle hỏi đúng các tên này).
const SERVICE: &str = "org.kde.KWin.ScreenShot2";
const PATH: &str = "/org/kde/KWin/ScreenShot2";

/// Phiên bản API báo cho Spectacle. Từ bản 2 có `CaptureActiveWindow`, `CaptureActiveScreen`.
const API_VERSION: u32 = 2;

/// `QImage::Format_RGBX8888`: mỗi điểm ảnh 4 byte R, G, B, rồi một byte bỏ qua.
const QIMAGE_RGBX8888: u32 = 16;

/// Chờ vòng sự kiện chính chụp xong tối đa chừng này (Spectacle chờ 4 giây).
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// Thứ cần chụp.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Mọi màn hình.
    Workspace,
    /// Một màn hình, theo tên (`HDMI-A-1`, giống `QScreen::name()`).
    Screen(String),
    /// Màn hình đang có con trỏ.
    ActiveScreen,
    /// Cửa sổ đang chọn.
    ActiveWindow,
    /// Vùng chữ nhật, toạ độ logic.
    Area { x: i32, y: i32, w: u32, h: u32 },
    /// `0`: cửa sổ dưới con trỏ, `1`: màn hình dưới con trỏ (KWin bắt bấm chọn; ở đây lấy ngay).
    Interactive(u32),
}

/// Một yêu cầu chụp gửi từ luồng D-Bus sang vòng sự kiện chính.
pub struct Request {
    pub target: Target,
    pub include_cursor: bool,
    pub include_decoration: bool,
    reply: mpsc::Sender<Result<Shot, String>>,
}

/// Ảnh đã chụp: điểm ảnh 4 byte (R, G, B, bỏ qua), dòng trên cùng trước, mỗi dòng `width * 4`.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    /// Tỉ lệ màn hình (pixel thật trên pixel logic).
    pub scale: f64,
    pub pixels: Vec<u8>,
    /// Tên màn hình, khi chụp một màn hình.
    pub screen: Option<String>,
}

impl Shot {
    /// Cắt một vùng (pixel thật), tự thu lại cho nằm trong ảnh. `None` nếu vùng rỗng.
    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Shot> {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.width as i32), (y + h).min(self.height as i32));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (cw, ch) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let stride = self.width as usize * 4;
        let mut pixels = Vec::with_capacity(cw * ch * 4);
        for row in y0 as usize..y1 as usize {
            let start = row * stride + x0 as usize * 4;
            pixels.extend_from_slice(&self.pixels[start..start + cw * 4]);
        }
        Some(Shot { width: cw as u32, height: ch as u32, scale: self.scale, pixels, screen: None })
    }
}

/// Ghép ảnh của nhiều màn hình thành một, mỗi ảnh đặt ở góc `(x, y)` (pixel thật).
pub fn stitch(parts: &[((i32, i32), Shot)]) -> Option<Shot> {
    let left = parts.iter().map(|((x, _), _)| *x).min()?;
    let top = parts.iter().map(|((_, y), _)| *y).min()?;
    let right = parts.iter().map(|((x, _), s)| x + s.width as i32).max()?;
    let bottom = parts.iter().map(|((_, y), s)| y + s.height as i32).max()?;
    let (w, h) = ((right - left) as usize, (bottom - top) as usize);
    let mut pixels = vec![0u8; w * h * 4];
    for ((x, y), s) in parts {
        let (ox, oy) = ((x - left) as usize, (y - top) as usize);
        let row_len = s.width as usize * 4;
        for row in 0..s.height as usize {
            let dst = (oy + row) * w * 4 + ox * 4;
            pixels[dst..dst + row_len].copy_from_slice(&s.pixels[row * row_len..(row + 1) * row_len]);
        }
    }
    let scale = parts.first().map_or(1.0, |(_, s)| s.scale);
    Some(Shot { width: w as u32, height: h as u32, scale, pixels, screen: None })
}

/// Mở dịch vụ D-Bus cho Spectacle. Lỗi (không có session bus, hoặc KWin đang giữ tên này vì phiên
/// Plasma còn chạy) chỉ ghi ra log: compositor vẫn chạy, chỉ là không chụp được bằng Spectacle.
pub fn start(handle: &LoopHandle<'static, LoopData>) {
    let (tx, rx) = channel::channel::<Request>();
    let source = handle.insert_source(rx, |event, _, data| {
        if let Event::Msg(req) = event {
            let result = data.state.capture(&req.target, req.include_cursor, req.include_decoration);
            if let Err(e) = &result {
                eprintln!("Chụp màn hình ({:?}) không được: {e}", req.target);
            }
            let _ = req.reply.send(result);
        }
    });
    if source.is_err() {
        eprintln!("Không nhận được yêu cầu chụp màn hình (lỗi vòng sự kiện).");
        return;
    }
    let spawned = std::thread::Builder::new().name("screenshot-dbus".into()).spawn(move || {
        if let Err(e) = serve(tx) {
            eprintln!("Không mở được dịch vụ chụp màn hình cho Spectacle (D-Bus {SERVICE}): {e}");
        }
    });
    if let Err(e) = spawned {
        eprintln!("Không chạy được luồng chụp màn hình: {e}");
    }
}

fn serve(tx: Sender<Request>) -> zbus::Result<()> {
    let _connection = zbus::blocking::connection::Builder::session()?
        .serve_at(PATH, ScreenShot2 { tx: Mutex::new(tx) })?
        .name(SERVICE)?
        .build()?;
    eprintln!("Đã mở dịch vụ chụp màn hình cho Spectacle (D-Bus {SERVICE}).");
    // Kết nối tự phục vụ ở luồng riêng của zbus; luồng này chỉ giữ cho nó sống.
    loop {
        std::thread::park();
    }
}

struct ScreenShot2 {
    tx: Mutex<Sender<Request>>,
}

type Results = HashMap<String, OwnedValue>;

impl ScreenShot2 {
    /// Nhờ vòng sự kiện chính chụp, trả lời Spectacle, rồi ghi điểm ảnh vào ống ở luồng riêng.
    fn run(&self, target: Target, options: &Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        let flag = |key: &str| options.get(key).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
        let (reply, answer) = mpsc::channel();
        let request = Request {
            target,
            include_cursor: flag("include-cursor"),
            include_decoration: flag("include-decoration"),
            reply,
        };
        let failed = |msg: &str| zbus::fdo::Error::Failed(msg.to_string());
        self.tx.lock().map_err(|_| failed("dịch vụ chụp màn hình bị lỗi"))?.send(request).map_err(|_| failed("compositor đã dừng"))?;
        let shot = answer
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|_| failed("compositor không trả lời kịp"))?
            .map_err(zbus::fdo::Error::Failed)?;

        let mut results = Results::new();
        results.insert("type".into(), OwnedValue::from(Str::from("raw")));
        results.insert("width".into(), OwnedValue::from(shot.width));
        results.insert("height".into(), OwnedValue::from(shot.height));
        results.insert("stride".into(), OwnedValue::from(shot.width * 4));
        results.insert("format".into(), OwnedValue::from(QIMAGE_RGBX8888));
        results.insert("scale".into(), OwnedValue::from(shot.scale));
        if let Some(screen) = shot.screen {
            results.insert("screen".into(), OwnedValue::from(Str::from(screen)));
        }
        let pixels = shot.pixels;
        let writer = std::thread::Builder::new().name("screenshot-pipe".into()).spawn(move || {
            let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(pipe));
            // Spectacle đóng ống (huỷ, lỗi) thì ghi lỗi; không sao, Rust bỏ qua SIGPIPE.
            let _ = file.write_all(&pixels);
        });
        writer.map_err(|e| failed(&format!("không ghi được ảnh: {e}")))?;
        Ok(results)
    }
}

#[zbus::interface(name = "org.kde.KWin.ScreenShot2")]
impl ScreenShot2 {
    #[zbus(property)]
    fn version(&self) -> u32 {
        API_VERSION
    }

    fn capture_workspace(&self, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::Workspace, &options, pipe)
    }

    fn capture_screen(&self, name: String, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::Screen(name), &options, pipe)
    }

    fn capture_active_screen(&self, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::ActiveScreen, &options, pipe)
    }

    fn capture_active_window(&self, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::ActiveWindow, &options, pipe)
    }

    fn capture_area(&self, x: i32, y: i32, width: u32, height: u32, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::Area { x, y, w: width, h: height }, &options, pipe)
    }

    fn capture_interactive(&self, kind: u32, options: Results, pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        self.run(Target::Interactive(kind), &options, pipe)
    }

    /// Mã cửa sổ của KWin (UUID) không có ở đây: Spectacle không dùng hàm này để chụp.
    fn capture_window(&self, _handle: String, _options: Results, _pipe: OwnedFd) -> zbus::fdo::Result<Results> {
        Err(zbus::fdo::Error::NotSupported("chưa hỗ trợ chụp cửa sổ theo mã".into()))
    }
}

impl Comp {
    /// Chụp theo yêu cầu của Spectacle (chạy trong vòng sự kiện chính).
    pub fn capture(&mut self, target: &Target, cursor: bool, decoration: bool) -> Result<Shot, String> {
        if self.lock.active() {
            return Err("màn hình đang khoá".into());
        }
        let pointer = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        match target {
            Target::Screen(name) => {
                let output = self.space.outputs().find(|o| o.name() == *name).cloned();
                let output = output.ok_or_else(|| format!("không có màn hình {name}"))?;
                self.shot_of_output(&output, cursor)
            }
            Target::ActiveScreen | Target::Interactive(1) => {
                let output = self.output_at(pointer).ok_or("không có màn hình nào")?;
                self.shot_of_output(&output, cursor)
            }
            Target::Workspace => self.shot_of_workspace(cursor),
            Target::Area { x, y, w, h } => {
                let (origin, shot) = self.workspace_with_origin(cursor)?;
                let s = shot.scale;
                let px = |v: f64| (v * s).round() as i32;
                shot.crop(px((x - origin.x) as f64), px((y - origin.y) as f64), px(*w as f64), px(*h as f64))
                    .ok_or_else(|| "vùng cần chụp nằm ngoài màn hình".into())
            }
            Target::ActiveWindow => {
                let id = self.desks.focused().ok_or("không có cửa sổ nào đang chọn")?;
                self.shot_of_window(id, cursor, decoration)
            }
            Target::Interactive(_) => {
                let id = self.window_id_under(pointer).or_else(|| self.desks.focused()).ok_or("không có cửa sổ nào")?;
                self.shot_of_window(id, cursor, decoration)
            }
        }
    }

    fn output_at(&self, pos: Point<f64, Logical>) -> Option<Output> {
        let inside = self.space.outputs().find(|o| self.space.output_geometry(o).is_some_and(|g| g.to_f64().contains(pos)));
        inside.or_else(|| self.space.outputs().next()).cloned()
    }

    fn shot_of_output(&mut self, output: &Output, cursor: bool) -> Result<Shot, String> {
        let (width, height, pixels) = self.render_output_pixels(output, cursor)?;
        let scale = output.current_scale().fractional_scale();
        Ok(Shot { width: width as u32, height: height as u32, scale, pixels, screen: Some(output.name()) })
    }

    fn shot_of_workspace(&mut self, cursor: bool) -> Result<Shot, String> {
        self.workspace_with_origin(cursor).map(|(_, shot)| shot)
    }

    /// Ảnh mọi màn hình ghép lại, kèm góc trên trái của cả vùng (toạ độ logic). Các màn hình đặt
    /// theo chỗ của chúng, tính bằng tỉ lệ của màn hình đầu tiên.
    fn workspace_with_origin(&mut self, cursor: bool) -> Result<(Point<i32, Logical>, Shot), String> {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let first = outputs.first().ok_or("không có màn hình nào")?;
        let scale = first.current_scale().fractional_scale();
        let mut parts = Vec::new();
        let mut origin: Option<Point<i32, Logical>> = None;
        for output in &outputs {
            let Some(geo) = self.space.output_geometry(output) else { continue };
            origin = Some(origin.map_or(geo.loc, |o| (o.x.min(geo.loc.x), o.y.min(geo.loc.y)).into()));
            let at = ((geo.loc.x as f64 * scale).round() as i32, (geo.loc.y as f64 * scale).round() as i32);
            parts.push((at, self.shot_of_output(output, cursor)?));
        }
        if parts.len() == 1 {
            let (_, shot) = parts.remove(0);
            return Ok((origin.unwrap_or_default(), shot));
        }
        let shot = stitch(&parts).ok_or("không có màn hình nào")?;
        Ok((origin.unwrap_or_default(), shot))
    }

    /// Ảnh một cửa sổ: cắt từ ảnh màn hình chứa nó (kèm thanh tiêu đề của compositor nếu có và
    /// Spectacle muốn lấy cả viền).
    fn shot_of_window(&mut self, id: layout::WinId, cursor: bool, decoration: bool) -> Result<Shot, String> {
        let window = self.desks.window(id).cloned().ok_or("cửa sổ đã đóng")?;
        let loc = self.space.element_location(&window).ok_or("cửa sổ đang ẩn")?;
        let size = window.geometry().size;
        let top = if decoration { self.deco_top(id) } else { 0 };
        let frame: Rectangle<i32, Logical> = Rectangle::new((loc.x, loc.y - top).into(), (size.w, size.h + top).into());
        let center = frame.loc.to_f64() + frame.size.to_f64().downscale(2.0).to_point();
        let output = self.output_at(center).ok_or("không có màn hình nào")?;
        let out = self.space.output_geometry(&output).ok_or("màn hình chưa sẵn sàng")?;
        let shot = self.shot_of_output(&output, cursor)?;
        let s = shot.scale;
        let px = |v: i32| (v as f64 * s).round() as i32;
        shot.crop(px(frame.loc.x - out.loc.x), px(frame.loc.y - out.loc.y), px(frame.size.w), px(frame.size.h))
            .ok_or_else(|| "cửa sổ nằm ngoài màn hình".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ảnh `w×h`, mỗi điểm ảnh ghi toạ độ của nó (x, y, số hiệu ảnh, 255).
    fn image(w: u32, h: u32, tag: u8) -> Shot {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[x as u8, y as u8, tag, 255]);
            }
        }
        Shot { width: w, height: h, scale: 1.0, pixels, screen: None }
    }

    fn at(s: &Shot, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * s.width + x) * 4) as usize;
        s.pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn crop_keeps_rows_and_clamps() {
        let s = image(10, 8, 1);
        let c = s.crop(2, 3, 4, 2).unwrap();
        assert_eq!((c.width, c.height), (4, 2));
        assert_eq!(at(&c, 0, 0), [2, 3, 1, 255]);
        assert_eq!(at(&c, 3, 1), [5, 4, 1, 255]);
        // Lọt ra ngoài thì thu lại.
        let c = s.crop(-3, 6, 100, 100).unwrap();
        assert_eq!((c.width, c.height), (10, 2));
        assert_eq!(at(&c, 0, 0), [0, 6, 1, 255]);
        assert!(s.crop(20, 0, 5, 5).is_none());
        assert!(s.crop(0, 0, 0, 5).is_none());
    }

    #[test]
    fn stitch_places_screens_side_by_side() {
        let a = image(4, 3, 1);
        let b = image(2, 5, 2);
        let s = stitch(&[((0, 0), a), ((4, 0), b)]).unwrap();
        assert_eq!((s.width, s.height), (6, 5));
        assert_eq!(at(&s, 3, 2), [3, 2, 1, 255]);
        assert_eq!(at(&s, 4, 4), [0, 4, 2, 255]);
        assert_eq!(at(&s, 0, 4), [0, 0, 0, 0], "chỗ không có màn hình để trống");
        assert!(stitch(&[]).is_none());
    }
}
