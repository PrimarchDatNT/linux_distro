#![cfg(target_os = "linux")]
//! Các giao thức Wayland: mỗi file một nhóm giao thức, gồm `*Handler` của Smithay cho `Comp` và
//! `delegate_*!` của nó. Chỉ thư mục này được cài handler và delegate; việc thật (xếp cửa sổ, khoá
//! màn hình…) nằm ở `state`, file ở đây chỉ chuyển yêu cầu của app sang đó.

mod activation;
mod compositor;
mod decoration;
mod dmabuf;
mod input_method;
mod layer_shell;
mod output;
pub mod seat;
mod session_lock;
mod xdg_foreign;
mod xdg_shell;
