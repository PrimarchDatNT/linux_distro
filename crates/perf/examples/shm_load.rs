//! Tải giả của một app vẽ bằng CPU (Qt Widgets như Telegram, Konsole): một cửa sổ gửi ảnh trong bộ nhớ
//! thường (wl_shm) đều đặn theo đồng hồ riêng, không chờ frame callback, mỗi lần chỉ báo đổi một vùng.
//! Để đo compositor chép ảnh lên GPU (`tre --stats`, `tre-perf`) mà không cần màn hình lớn: `--scale 2`
//! trên màn 1080p cho ảnh 3840×2160 như cửa sổ toàn màn hình ở 4K.
//!
//! ```sh
//! cargo run --release -p perf --example shm_load -- [--scale 2] [--rate 90] [--damage full|row|emoji] [--seconds 20]
//! ```
//!
//! Telegram mở chat có emoji động commit ~90 lần/giây, rải đều trong mỗi chu kỳ màn hình (đo trên desktop
//! 1080p ngày 11/12/2026); rê chuột qua danh sách tin nhắn thì vùng đổi lớn hơn.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("shm_load chỉ chạy trong phiên Wayland trên Linux");
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    linux::run()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::time::{Duration, Instant};

    use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
    use smithay_client_toolkit::output::{OutputHandler, OutputState};
    use smithay_client_toolkit::reexports::calloop::EventLoop;
    use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
    use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
    use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
    use smithay_client_toolkit::reexports::client::protocol::{wl_output, wl_shm, wl_surface};
    use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
    use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
    use smithay_client_toolkit::shell::WaylandSurface;
    use smithay_client_toolkit::shell::xdg::XdgShell;
    use smithay_client_toolkit::shell::xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler};
    use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
    use smithay_client_toolkit::shm::{Shm, ShmHandler};
    use smithay_client_toolkit::{delegate_registry, registry_handlers};

    /// Vùng báo đổi mỗi lần commit.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Damage {
        /// Cả cửa sổ (cuộn, vẽ lại hết).
        Full,
        /// Một hàng ngang cao 64 px logic (rê chuột qua một tin nhắn).
        Row,
        /// Bốn ô 48 px logic (emoji động).
        Emoji,
    }

    struct Opts {
        scale: i32,
        rate: f64,
        damage: Damage,
        seconds: f64,
    }

    fn opts() -> Result<Opts, String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
        let damage = match value("--damage").as_deref() {
            None | Some("full") => Damage::Full,
            Some("row") => Damage::Row,
            Some("emoji") => Damage::Emoji,
            Some(other) => return Err(format!("--damage {other}: chọn full, row hoặc emoji")),
        };
        let num = |f: &str, d: f64| value(f).map_or(Ok(d), |v| v.parse::<f64>().map_err(|_| format!("{f} {v}: không phải số")));
        Ok(Opts { scale: num("--scale", 1.0)?.max(1.0) as i32, rate: num("--rate", 90.0)?.max(1.0), damage, seconds: num("--seconds", 20.0)? })
    }

    struct Load {
        registry_state: RegistryState,
        output_state: OutputState,
        shm: Shm,
        pool: SlotPool,
        window: Window,
        buffers: Vec<Buffer>,
        /// Cỡ logic theo configure của compositor.
        size: (u32, u32),
        configured: bool,
        scale: i32,
        damage: Damage,
        commits: u64,
        tick: u8,
        exit: bool,
    }

    impl Load {
        /// Các vùng đổi trong ảnh (pixel thật) cho cỡ hiện tại.
        fn regions(&self) -> Vec<(i32, i32, i32, i32)> {
            let (w, h) = ((self.size.0 as i32) * self.scale, (self.size.1 as i32) * self.scale);
            let s = self.scale;
            match self.damage {
                Damage::Full => vec![(0, 0, w, h)],
                Damage::Row => vec![(0, (h / 2).min(h - 64 * s).max(0), w, (64 * s).min(h))],
                Damage::Emoji => (0..4).map(|i| ((40 + i * 80) * s, 40 * s, 48 * s, 48 * s)).filter(|r| r.0 + r.2 <= w && r.1 + r.3 <= h).collect(),
            }
        }

        /// Vẽ và gửi một ảnh mới: đổi màu đúng vùng báo đổi, như app vẽ lại phần đó.
        fn commit(&mut self) {
            if !self.configured {
                return;
            }
            let (w, h) = ((self.size.0 as i32) * self.scale, (self.size.1 as i32) * self.scale);
            let stride = w * 4;
            // Bộ đệm compositor đã trả (không còn giữ); hết thì cấp thêm, tối đa 3 như Qt.
            self.buffers.retain(|b| b.height() == h && b.stride() == stride);
            let free = self.buffers.iter().position(|b| b.canvas(&mut self.pool).is_some());
            let index = match free {
                Some(i) => i,
                None if self.buffers.len() < 3 => match self.pool.create_buffer(w, h, stride, wl_shm::Format::Argb8888) {
                    Ok((b, canvas)) => {
                        canvas.fill(0x30);
                        self.buffers.push(b);
                        self.buffers.len() - 1
                    }
                    Err(e) => {
                        eprintln!("không cấp được bộ đệm: {e}");
                        return;
                    }
                },
                None => return,
            };
            self.tick = self.tick.wrapping_add(7);
            let regions = self.regions();
            let color = [self.tick, 255 - self.tick, 0x80, 0xff];
            let Some(canvas) = self.buffers[index].canvas(&mut self.pool) else { return };
            for &(x, y, rw, rh) in &regions {
                for row in y..y + rh {
                    let start = (row * stride + x * 4) as usize;
                    for px in canvas[start..start + (rw * 4) as usize].as_chunks_mut::<4>().0 {
                        *px = color;
                    }
                }
            }
            let surface = self.window.wl_surface();
            if self.buffers[index].attach_to(surface).is_err() {
                return;
            }
            for &(x, y, rw, rh) in &regions {
                surface.damage_buffer(x, y, rw, rh);
            }
            surface.commit();
            self.commits += 1;
        }
    }

    impl CompositorHandler for Load {
        fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
        fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
        /// Không xin frame callback: app này vẽ theo đồng hồ riêng (như Telegram).
        fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
        fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
        fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    }

    impl WindowHandler for Load {
        fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
            self.exit = true;
        }

        fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _: u32) {
            let w = configure.new_size.0.map_or(1280, |v| v.get());
            let h = configure.new_size.1.map_or(720, |v| v.get());
            self.size = (w, h);
            self.configured = true;
            // Configure phải được trả lời bằng một ảnh đúng cỡ mới, cả ảnh.
            let damage = std::mem::replace(&mut self.damage, Damage::Full);
            self.commit();
            self.damage = damage;
        }
    }

    impl OutputHandler for Load {
        fn output_state(&mut self) -> &mut OutputState {
            &mut self.output_state
        }
        fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
        fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
        fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    }

    impl ShmHandler for Load {
        fn shm_state(&mut self) -> &mut Shm {
            &mut self.shm
        }
    }

    delegate_registry!(Load);

    impl ProvidesRegistryState for Load {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry_state
        }
        registry_handlers![OutputState];
    }

    smithay_client_toolkit::delegate_dispatch2!(Load);

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let o = opts()?;
        let conn = Connection::connect_to_env()?;
        let (globals, event_queue) = registry_queue_init(&conn)?;
        let qh = event_queue.handle();
        let mut event_loop: EventLoop<'static, Load> = EventLoop::try_new()?;
        WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;
        let compositor = CompositorState::bind(&globals, &qh)?;
        let xdg = XdgShell::bind(&globals, &qh)?;
        let shm = Shm::bind(&globals, &qh)?;
        let surface = compositor.create_surface(&qh);
        surface.set_buffer_scale(o.scale);
        let window = xdg.create_window(surface, WindowDecorations::ServerDefault, &qh);
        window.set_title(format!("shm-load ×{} {:?} {} Hz", o.scale, o.damage, o.rate));
        window.set_app_id("tre.shm-load");
        window.commit();
        let pool = SlotPool::new(1920 * 1080 * 4, &shm)?;
        let mut load = Load {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            shm,
            pool,
            window,
            buffers: Vec::new(),
            size: (0, 0),
            configured: false,
            scale: o.scale,
            damage: o.damage,
            commits: 0,
            tick: 0,
            exit: false,
        };
        // Đồng hồ riêng, lệch pha với màn hình, như timer của app.
        let period = Duration::from_secs_f64(1.0 / o.rate);
        let mut next = Instant::now() + period;
        event_loop.handle().insert_source(Timer::from_duration(period), move |_, _, load: &mut Load| {
            load.commit();
            next += period;
            let now = Instant::now();
            if next < now {
                next = now + period;
            }
            TimeoutAction::ToInstant(next)
        })?;
        let start = Instant::now();
        while !load.exit && start.elapsed().as_secs_f64() < o.seconds {
            event_loop.dispatch(Duration::from_millis(50), &mut load)?;
        }
        let secs = start.elapsed().as_secs_f64();
        println!(
            "{} lần commit trong {secs:.1} giây ({:.1}/giây), ảnh {}×{}",
            load.commits,
            load.commits as f64 / secs,
            load.size.0 as i32 * o.scale,
            load.size.1 as i32 * o.scale
        );
        Ok(())
    }
}
