#![cfg(target_os = "linux")]
//! Kiểm tra mật khẩu qua PAM (libpam của Linux-PAM), gọi thẳng bằng FFI.
//!
//! Dùng dịch vụ PAM `linux-distro-lock` (gói cài `/etc/pam.d/linux-distro-lock`, nội dung
//! `auth include login` giống swaylock); không có file đó thì dùng thẳng `login`. Chương trình
//! chạy bằng quyền người dùng thường: pam_unix tự nhờ unix_chkpwd (setuid) đọc mật khẩu.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr;

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_PERM_DENIED: c_int = 6;
const PAM_AUTH_ERR: c_int = 7;
const PAM_AUTHINFO_UNAVAIL: c_int = 9;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_ACCT_EXPIRED: c_int = 13;
const PAM_CONV_ERR: c_int = 19;
const PAM_REFRESH_CRED: c_int = 0x0010;

const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int;

#[repr(C)]
struct PamConv {
    conv: ConvFn,
    appdata_ptr: *mut c_void,
}

#[repr(C)]
struct PamHandle {
    _private: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut PamHandle) -> c_int;
    fn pam_authenticate(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_setcred(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut PamHandle, status: c_int) -> c_int;
    fn pam_strerror(pamh: *mut PamHandle, errnum: c_int) -> *const c_char;
}

/// Dữ liệu cho hàm hội thoại: mật khẩu để trả lời, và lời nhắn PAM gửi ra (ví dụ "tài khoản bị
/// tạm khoá vì sai nhiều lần").
struct Conversation {
    password: CString,
    messages: Vec<String>,
}

/// PAM hỏi: câu hỏi nào cũng trả lời bằng mật khẩu, lời nhắn thì giữ lại để hiện lên màn khoá.
extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    if count <= 0 || count > 32 || messages.is_null() || responses.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    // An toàn: appdata là &mut Conversation do authenticate() truyền vào, còn sống suốt lúc PAM chạy.
    let conv = unsafe { &mut *(appdata as *mut Conversation) };
    // PAM giải phóng mảng trả lời bằng free(), nên phải cấp bằng calloc của libc.
    let replies = unsafe { libc::calloc(count as usize, size_of::<PamResponse>()) } as *mut PamResponse;
    if replies.is_null() {
        return PAM_BUF_ERR;
    }
    for i in 0..count as usize {
        // Linux-PAM: `messages` là mảng các con trỏ tới từng câu.
        let m = unsafe { &**messages.add(i) };
        match m.msg_style {
            PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                let copy = unsafe { libc::strdup(conv.password.as_ptr()) };
                if copy.is_null() {
                    unsafe { free_replies(replies, i) };
                    return PAM_BUF_ERR;
                }
                unsafe { (*replies.add(i)).resp = copy };
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => {
                if !m.msg.is_null() {
                    let text = unsafe { CStr::from_ptr(m.msg) }.to_string_lossy().trim().to_string();
                    if !text.is_empty() {
                        conv.messages.push(text);
                    }
                }
            }
            _ => {
                unsafe { free_replies(replies, i) };
                return PAM_CONV_ERR;
            }
        }
    }
    unsafe { *responses = replies };
    PAM_SUCCESS
}

/// Xoá trắng rồi giải phóng `n` câu trả lời đầu và cả mảng.
unsafe fn free_replies(replies: *mut PamResponse, n: usize) {
    for i in 0..n {
        let r = unsafe { (*replies.add(i)).resp };
        if !r.is_null() {
            unsafe {
                let len = libc::strlen(r);
                for j in 0..len {
                    ptr::write_volatile(r.add(j), 0);
                }
                libc::free(r as *mut c_void);
            }
        }
    }
    unsafe { libc::free(replies as *mut c_void) };
}

/// Ghi đè bằng số 0 rồi bỏ một chuỗi bí mật.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        // An toàn: ghi vào vùng nhớ hợp lệ; write_volatile để trình biên dịch không bỏ qua.
        unsafe { ptr::write_volatile(b, 0) };
    }
}

/// Kiểm tra mật khẩu của `user`. Sai thì trả về lý do để hiện lên màn khoá.
pub fn authenticate(user: &str, password: &str) -> Result<(), String> {
    let service = if Path::new("/etc/pam.d/linux-distro-lock").exists() { "linux-distro-lock" } else { "login" };
    let service = CString::new(service).expect("tên dịch vụ không có byte 0");
    let user = CString::new(user).map_err(|_| "Tên người dùng không hợp lệ".to_string())?;
    let password = CString::new(password).map_err(|_| "Mật khẩu có ký tự không hợp lệ".to_string())?;
    let mut conv_data = Conversation { password, messages: Vec::new() };
    let conv = PamConv { conv: converse, appdata_ptr: &mut conv_data as *mut Conversation as *mut c_void };

    let mut handle: *mut PamHandle = ptr::null_mut();
    // An toàn: các chuỗi và conv còn sống tới khi pam_end chạy xong.
    let rc = unsafe { pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut handle) };
    if rc != PAM_SUCCESS || handle.is_null() {
        wipe_conversation(conv_data);
        return Err(format!("Không khởi động được PAM (mã {rc})"));
    }
    let rc = unsafe { pam_authenticate(handle, 0) };
    let result = if rc == PAM_SUCCESS {
        // Làm mới chứng chỉ (Kerberos…), như swaylock; lỗi ở bước này không ngăn mở khoá.
        unsafe { pam_setcred(handle, PAM_REFRESH_CRED) };
        Ok(())
    } else {
        let fallback = match rc {
            PAM_AUTH_ERR => "Sai mật khẩu".to_string(),
            PAM_MAXTRIES => "Sai quá nhiều lần, chờ một lúc rồi thử lại".to_string(),
            PAM_USER_UNKNOWN => "Hệ thống không biết người dùng này".to_string(),
            PAM_PERM_DENIED => "Không được phép mở khoá".to_string(),
            PAM_ACCT_EXPIRED => "Tài khoản đã hết hạn".to_string(),
            PAM_AUTHINFO_UNAVAIL => "Không đọc được thông tin mật khẩu".to_string(),
            _ => {
                let s = unsafe { pam_strerror(handle, rc) };
                if s.is_null() { format!("PAM báo lỗi {rc}") } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() }
            }
        };
        // Lời nhắn của PAM (nếu có, ví dụ tài khoản đang bị tạm khoá) rõ hơn mã lỗi chung chung.
        Err(conv_data.messages.first().cloned().unwrap_or(fallback))
    };
    unsafe { pam_end(handle, rc) };
    wipe_conversation(conv_data);
    result
}

fn wipe_conversation(conv: Conversation) {
    let mut bytes = conv.password.into_bytes();
    wipe(&mut bytes);
}
