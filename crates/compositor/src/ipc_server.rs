#![cfg(target_os = "linux")]
//! Máy chủ IPC cho thanh bar (giao thức trong crate `ipc`): gửi trạng thái mỗi khi có thay đổi,
//! nhận lệnh khi người dùng bấm trên bar.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use ipc::{Command, State, WindowInfo};
use layout::WinId;
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{EventLoop, Interest, Mode as LoopMode, PostAction};
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

use crate::LoopData;
use crate::desks::Desk;
use crate::state::Comp;

#[derive(Default)]
pub struct Ipc {
    pub path: Option<PathBuf>,
    clients: Vec<(u64, UnixStream)>,
    next_client: u64,
    /// Tin trạng thái gửi gần nhất, để khỏi gửi lại khi không có gì đổi.
    last: String,
}

/// Mở socket IPC cho phiên Wayland `socket_name` và đăng ký vào vòng lặp sự kiện.
pub fn init(event_loop: &mut EventLoop<'static, LoopData>, state: &mut Comp) -> std::io::Result<PathBuf> {
    let path = ipc::socket_path(&state.socket_name.to_string_lossy());
    let _ = std::fs::remove_file(&path); // socket cũ của một phiên đã sập
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    event_loop
        .handle()
        .insert_source(Generic::new(listener, Interest::READ, LoopMode::Level), |_, listener, data| {
            loop {
                match listener.as_ref().accept() {
                    Ok((stream, _)) => data.state.add_ipc_client(stream),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        eprintln!("IPC: không nhận được kết nối: {e}");
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.error)?;
    state.ipc.path = Some(path.clone());
    Ok(path)
}

impl Comp {
    fn add_ipc_client(&mut self, stream: UnixStream) {
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let Ok(mut writer) = stream.try_clone() else { return };
        let id = self.ipc.next_client;
        self.ipc.next_client += 1;
        // Gửi ngay trạng thái hiện tại cho bar vừa kết nối.
        if writer.write_all(ipc::encode(&self.ipc_state()).as_bytes()).is_err() {
            return;
        }
        self.ipc.clients.push((id, writer));

        let mut lines = ipc::LineBuffer::default();
        let source = Generic::new(stream, Interest::READ, LoopMode::Level);
        let inserted = self.loop_handle.insert_source(source, move |_, stream, data| {
            let mut buf = [0u8; 4096];
            loop {
                let mut reader: &UnixStream = stream.as_ref();
                match reader.read(&mut buf) {
                    Ok(0) => {
                        data.state.ipc.clients.retain(|(c, _)| *c != id);
                        return Ok(PostAction::Remove);
                    }
                    Ok(n) => {
                        for line in lines.push(&buf[..n]) {
                            match ipc::decode::<Command>(&line) {
                                Some(cmd) => data.state.run_command(cmd),
                                None => eprintln!("IPC: bỏ qua tin không hiểu: {line}"),
                            }
                        }
                        data.state.queue_redraw();
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Err(_) => {
                        data.state.ipc.clients.retain(|(c, _)| *c != id);
                        return Ok(PostAction::Remove);
                    }
                }
            }
        });
        if inserted.is_err() {
            self.ipc.clients.retain(|(c, _)| *c != id);
        }
    }

    /// Trạng thái gửi cho thanh bar.
    pub fn ipc_state(&self) -> State {
        let info = |id: WinId, desk: u8| {
            let toplevel = self.desks.window(id).and_then(|w| w.toplevel().cloned());
            let pid = toplevel
                .as_ref()
                .and_then(|t| t.wl_surface().client())
                .and_then(|c| c.get_credentials(&self.display_handle).ok())
                .map(|c| c.pid as u32);
            let (title, app_id) = toplevel
                .as_ref()
                .map(|t| {
                    with_states(t.wl_surface(), |states| {
                        states
                            .data_map
                            .get::<XdgToplevelSurfaceData>()
                            .map(|d| {
                                let d = d.lock().expect("khoá dữ liệu toplevel");
                                (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default())
                            })
                            .unwrap_or_default()
                    })
                })
                .unwrap_or_default();
            let minimized = self.desks.float_of(id).is_some_and(|f| f.is_minimized(id));
            WindowInfo { id, title, app_id, desk, minimized, pid }
        };
        let mut windows: Vec<WindowInfo> = self.desks.tabs.list().iter().map(|&id| info(id, 1)).collect();
        windows.extend(self.desks.tree.windows().into_iter().map(|id| info(id, 2)));
        windows.extend(self.desks.floating.list().into_iter().map(|id| info(id, 3)));
        // Cửa sổ ở lớp nổi hiện trên mọi desktop: báo thuộc desktop đang xem để bar luôn có tab
        // của nó (bấm để hiện lại khi đã thu nhỏ).
        let desk = self.desks.desk.number();
        windows.extend(self.desks.popups.list().into_iter().map(|id| info(id, desk)));
        State { desk: self.desks.desk.number(), windows, focused: self.desks.focused() }
    }

    /// Báo mọi bar: mở/đóng một phần giao diện (menu ứng dụng).
    pub fn send_toggle(&mut self, surface: ipc::BarSurface) {
        let line = ipc::encode(&ipc::Toggle { toggle: surface });
        self.ipc.clients.retain_mut(|(_, s)| s.write_all(line.as_bytes()).is_ok());
    }

    /// Báo mọi bar: vừa bấm (hoặc đang giữ) một phím âm lượng / độ sáng.
    pub fn send_key(&mut self, press: ipc::KeyPress) {
        let line = ipc::encode(&press);
        self.ipc.clients.retain_mut(|(_, s)| s.write_all(line.as_bytes()).is_ok());
    }

    /// Gửi trạng thái cho mọi bar đang kết nối, nếu có thay đổi. Bar nào không nhận được thì bỏ.
    pub fn broadcast(&mut self) {
        let line = ipc::encode(&self.ipc_state());
        if line == self.ipc.last {
            return;
        }
        self.ipc.last = line;
        let Ipc { clients, last, .. } = &mut self.ipc;
        clients.retain_mut(|(_, s)| s.write_all(last.as_bytes()).is_ok());
    }

    fn run_command(&mut self, cmd: Command) {
        // Đang khoá thì không làm gì theo lệnh từ bên ngoài (bar cũng không hiện lúc này).
        if self.lock.active() {
            return;
        }
        match cmd {
            Command::Desk { desk } => self.desks.desk = Desk::from_number(desk).unwrap_or(self.desks.desk),
            Command::Activate { id } => self.desks.focus(id),
            Command::Close { id } => {
                if let Some(t) = self.desks.window(id).and_then(|w| w.toplevel()) {
                    t.send_close();
                }
            }
            Command::Terminal => crate::input::spawn_terminal(self.config.terminal.as_deref()),
            Command::Launch { command, terminal } => {
                if terminal {
                    crate::input::spawn_terminal_with(self.config.terminal.as_deref(), &["-e", "sh", "-c", &command]);
                } else {
                    // Konsole mở từ menu ứng dụng cũng gọn như Super+Enter: ẩn thanh menu, thanh công cụ.
                    let command = crate::apps::launch_command(&command);
                    let mut cmd = std::process::Command::new("sh");
                    cmd.args(["-c", &command]);
                    if let Some(home) = std::env::var_os("HOME") {
                        cmd.current_dir(home);
                    }
                    if let Err(e) = crate::children::spawn(&mut cmd) {
                        eprintln!("Không chạy được {command}: {e}");
                    }
                }
            }
            Command::Lock => {
                self.spawn_locker();
                return;
            }
            Command::Quit => {
                eprintln!("Thoát phiên theo yêu cầu từ thanh bar.");
                self.loop_signal.stop();
                return;
            }
        }
        self.arrange();
    }
}
