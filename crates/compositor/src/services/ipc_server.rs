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
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

use crate::state::LoopData;
use crate::state::desks::Desk;
use crate::state::Comp;
use crate::state::surface::{client_pid, toplevel_app_id};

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
                        let mut redraw = false;
                        for line in lines.push(&buf[..n]) {
                            match ipc::decode::<Command>(&line) {
                                // Hỏi số liệu: trả riêng cho người hỏi, không vẽ lại (khỏi làm lệch số liệu).
                                Some(Command::Stats { seconds, frames }) => data.state.reply_stats(id, seconds, frames),
                                Some(Command::Trace { frame, commit }) => data.state.reply_trace(id, frame, commit),
                                // Màn hình: trả lời riêng người hỏi (`tre --output`, state::displays).
                                Some(Command::Outputs) => {
                                    let outputs = data.state.outputs_info();
                                    data.state.reply(id, ipc::encode(&ipc::OutputsReply { outputs }));
                                }
                                Some(Command::ConfigureOutput { name, mode, scale }) => {
                                    let configure = data.state.configure_output(name.as_deref(), mode.as_deref(), scale.as_deref());
                                    data.state.reply(id, ipc::encode(&ipc::ConfigureReply { configure }));
                                }
                                Some(Command::ConfirmOutput) => {
                                    let configure = data.state.confirm_output();
                                    data.state.reply(id, ipc::encode(&ipc::ConfigureReply { configure }));
                                }
                                Some(Command::RevertOutput) => {
                                    let configure = data.state.revert_output_now();
                                    data.state.reply(id, ipc::encode(&ipc::ConfigureReply { configure }));
                                }
                                Some(cmd) => {
                                    data.state.run_command(cmd);
                                    redraw = true;
                                }
                                None => eprintln!("IPC: bỏ qua tin không hiểu: {line}"),
                            }
                        }
                        if redraw {
                            data.state.queue_redraw();
                        }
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

    /// Trả số liệu hiệu năng cho client `id` (lệnh `stats`, xem `domain::stats`).
    fn reply_stats(&mut self, id: u64, seconds: u32, frames: u32) {
        let app = |win: u64| {
            let toplevel = self.desks.window(win)?.toplevel()?.clone();
            let pid = client_pid(toplevel.wl_surface(), &self.display_handle);
            Some((toplevel_app_id(&toplevel), pid))
        };
        let stats = self.stats.report(std::time::Instant::now(), seconds, frames.min(2048), app);
        self.reply(id, ipc::encode(&ipc::StatsReply { stats }));
    }

    /// Trả khung hình và lần app vẽ mới cho client `id` (lệnh `trace` của `tre-perf`).
    fn reply_trace(&mut self, id: u64, since_frame: u64, since_commit: u64) {
        let app = |win: u64| {
            let toplevel = self.desks.window(win)?.toplevel()?.clone();
            let pid = client_pid(toplevel.wl_surface(), &self.display_handle);
            Some((toplevel_app_id(&toplevel), pid))
        };
        let trace = self.stats.trace(std::time::Instant::now(), since_frame, since_commit, app);
        self.reply(id, ipc::encode(&ipc::TraceReply { trace }));
    }

    /// Gửi tin trả lời (một dòng đã mã hoá) cho riêng client `id`. Socket đang ở chế độ không chặn: đổi sang chặn (tối đa
    /// 1 giây) để ghi trọn tin, rồi đổi lại.
    fn reply(&mut self, id: u64, line: String) {
        let Some((_, stream)) = self.ipc.clients.iter_mut().find(|(c, _)| *c == id) else { return };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(1)));
        let _ = stream.write_all(line.as_bytes());
        let _ = stream.set_nonblocking(true);
    }

    /// Trạng thái gửi cho thanh bar.
    pub fn ipc_state(&self) -> State {
        let info = |id: WinId, desk: u8| {
            let toplevel = self.desks.window(id).and_then(|w| w.toplevel().cloned());
            let pid = toplevel.as_ref().and_then(|t| client_pid(t.wl_surface(), &self.display_handle));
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
        State {
            desk: self.desks.desk.number(),
            windows,
            focused: self.desks.focused(),
            night_light: self.night.info(),
            accent: ui_kit::palette::hex(ui_kit::palette::accent()),
        }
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
        // Đang khoá thì không làm gì theo lệnh từ bên ngoài (bar cũng không hiện lúc này), trừ tắt màn
        // hình: không lộ gì, và script tắt màn hình chạy được cả khi màn khoá đang hiện.
        if self.lock.active() && cmd != Command::ScreenOff {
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
            Command::MoveWindow { id, desk } => {
                if let (Some(desk), true) = (Desk::from_number(desk), self.desks.window(id).is_some()) {
                    self.move_window(id, desk);
                }
            }
            Command::Minimize { id } => {
                self.desks.minimize(id);
            }
            Command::Terminal => crate::input::actions::spawn_terminal(&mut *self.launcher, self.config.terminal.as_deref()),
            Command::FocusPid { pid } => self.focus_pid(pid),
            Command::NightLight { on } => {
                self.night_set_enabled(on);
                return;
            }
            Command::NightTemperature { kelvin } => {
                self.night_set_temperature(kelvin);
                return;
            }
            Command::SetAccent { color } => {
                self.set_accent(&color);
                return;
            }
            // Trả lời ngay ở chỗ đọc lệnh (cần biết ai hỏi), xem `reply_stats`, `reply`.
            Command::Stats { .. } | Command::Trace { .. } | Command::Outputs | Command::ConfigureOutput { .. } | Command::ConfirmOutput | Command::RevertOutput => {}
            Command::Launch { command, terminal, app_ids } => {
                if terminal {
                    crate::input::actions::spawn_terminal_with(&mut *self.launcher, self.config.terminal.as_deref(), &["-e", "sh", "-c", &command]);
                } else {
                    // Kèm mã kích hoạt; app chỉ chạy một bản đang mở thì đưa cửa sổ của nó ra trước
                    // (`state::launch`). Konsole vẫn gọn như Super+Enter (apps::launch_command).
                    self.launch_app(&command, app_ids);
                }
            }
            Command::Lock => {
                self.spawn_locker();
                return;
            }
            Command::ScreenOff => {
                self.screen_off();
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
