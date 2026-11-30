#![cfg(target_os = "linux")]
//! Client layer-shell: một bề mặt neo trên cùng màn hình, giữ riêng 34 px, vẽ bằng bộ nhớ dùng
//! chung (wl_shm). Vòng lặp calloop nhận ba nguồn: sự kiện Wayland, tin IPC từ compositor, đồng hồ.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::EventLoop;
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};

use crate::draw::{self, Fonts, Frame, HEIGHT, Hit, Region};

/// Nút chuột trái (BTN_LEFT trong linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;

struct Bar {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    pointer: Option<wl_pointer::WlPointer>,

    configured: bool,
    width: u32,
    scale: i32,
    exit: bool,

    fonts: Fonts,
    state: ipc::State,
    clock: String,
    hover: Option<Hit>,
    regions: Vec<Region>,
    /// Đầu ghi của socket IPC, để gửi lệnh cho compositor.
    ipc: Option<UnixStream>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<Bar> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Top, Some("bar"), None);
    layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, HEIGHT);
    layer.set_exclusive_zone(HEIGHT as i32);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    // Commit đầu tiên chưa có ảnh; compositor trả lời bằng configure cho biết bề rộng.
    layer.commit();

    let fonts = Fonts::load().ok_or("không tìm thấy font nào để vẽ")?;
    let pool = SlotPool::new((1920 * HEIGHT * 4) as usize, &shm)?;
    let (ipc, channel) = connect_ipc();

    let mut bar = Bar {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool,
        layer,
        pointer: None,
        configured: false,
        width: 0,
        scale: 1,
        exit: false,
        fonts,
        state: ipc::State { desk: 2, ..Default::default() },
        clock: crate::clock(),
        hover: None,
        regions: Vec::new(),
        ipc,
    };

    if let Some(channel) = channel {
        event_loop
            .handle()
            .insert_source(channel, |event, _, bar| {
                if let channel::Event::Msg(state) = event {
                    bar.state = state;
                    bar.draw();
                }
            })
            .map_err(|e| e.error)?;
    }
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, bar| {
            let now = crate::clock();
            if now != bar.clock {
                bar.clock = now;
                bar.draw();
            }
            TimeoutAction::ToDuration(Duration::from_secs(5))
        })
        .map_err(|e| e.error)?;

    while !bar.exit {
        event_loop.dispatch(None, &mut bar)?;
    }
    Ok(())
}

/// Kết nối tới compositor. Một luồng riêng đọc từng dòng trạng thái và chuyển vào vòng lặp chính.
fn connect_ipc() -> (Option<UnixStream>, Option<Channel<ipc::State>>) {
    let path = std::env::var_os(ipc::ENV).map(std::path::PathBuf::from).or_else(|| {
        std::env::var("WAYLAND_DISPLAY").ok().map(|d| ipc::socket_path(&d))
    });
    let Some(path) = path else {
        eprintln!("Không biết socket của compositor ({} chưa đặt): bar chạy không có danh sách cửa sổ.", ipc::ENV);
        return (None, None);
    };
    let stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Không kết nối được {}: {e}. Bar chạy không có danh sách cửa sổ.", path.display());
            return (None, None);
        }
    };
    let Ok(reader) = stream.try_clone() else { return (Some(stream), None) };
    let (tx, rx) = channel::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Some(state) = ipc::decode::<ipc::State>(&line) {
                if tx.send(state).is_err() {
                    break;
                }
            }
        }
    });
    (Some(stream), Some(rx))
}

impl Bar {
    fn draw(&mut self) {
        if !self.configured || self.width == 0 {
            return;
        }
        let frame = Frame { state: &self.state, clock: &self.clock, hover: self.hover };
        let (canvas, regions) = draw::draw(&mut self.fonts, &frame, self.width, self.scale as f32);
        self.regions = regions;
        let (w, h) = (canvas.width as i32, canvas.height as i32);
        let Ok((buffer, data)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888) else {
            eprintln!("Không cấp được bộ nhớ cho ảnh {w}×{h}");
            return;
        };
        // Xrgb8888 little-endian: B, G, R, X.
        for (dst, src) in data.chunks_exact_mut(4).zip(canvas.pixels.chunks_exact(3)) {
            dst.copy_from_slice(&[src[2], src[1], src[0], 0xff]);
        }
        let surface = self.layer.wl_surface();
        surface.set_buffer_scale(self.scale);
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            self.layer.commit();
        }
    }

    fn send(&mut self, cmd: ipc::Command) {
        if let Some(stream) = &mut self.ipc {
            if stream.write_all(ipc::encode(&cmd).as_bytes()).is_err() {
                eprintln!("Mất kết nối với compositor.");
                self.ipc = None;
            }
        }
    }

    fn click(&mut self, hit: Hit) {
        let cmd = match hit {
            Hit::Desk(d) => ipc::Command::Desk { desk: d },
            Hit::Tab(id) => ipc::Command::Activate { id },
            Hit::Close(id) => ipc::Command::Close { id },
            Hit::Terminal => ipc::Command::Terminal,
        };
        self.send(cmd);
    }
}

impl CompositorHandler for Bar {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        if factor != self.scale {
            self.scale = factor.max(1);
            self.draw();
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Bar {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Bar {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        self.width = if configure.new_size.0 > 0 { configure.new_size.0 } else { 1280 };
        self.configured = true;
        self.draw();
    }
}

impl SeatHandler for Bar {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Bar {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            if &event.surface != self.layer.wl_surface() {
                continue;
            }
            let x = event.position.0 as f32;
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    let hover = draw::hit_test(&self.regions, x);
                    if hover != self.hover {
                        self.hover = hover;
                        self.draw();
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if self.hover.take().is_some() {
                        self.draw();
                    }
                }
                PointerEventKind::Press { button: BTN_LEFT, .. } => {
                    if let Some(hit) = draw::hit_test(&self.regions, x) {
                        self.click(hit);
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for Bar {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Bar);

impl ProvidesRegistryState for Bar {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Bar);
