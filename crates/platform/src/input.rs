//! Mã nút chuột của Linux (`BTN_LEFT`… trong linux/input-event-codes.h), dùng chung cho compositor
//! (libinput) và các client Wayland (`wl_pointer.button`).

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;
