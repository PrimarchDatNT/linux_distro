//! Nói chuyện với greetd (`man 7 greetd-ipc`): mỗi tin là độ dài (u32, thứ tự byte của máy) rồi một
//! chuỗi JSON. Đăng nhập = tạo phiên cho một người dùng, trả lời các câu hỏi của PAM (mật khẩu), rồi
//! xin mở phiên với lệnh và biến môi trường của phiên đã chọn. greetd chờ màn hình đăng nhập thoát rồi
//! mới mở phiên.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

/// Tin gửi cho greetd.
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request<'a> {
    CreateSession { username: &'a str },
    PostAuthMessageResponse { response: Option<&'a str> },
    StartSession { cmd: &'a [String], env: &'a [String] },
    CancelSession,
}

/// Tin greetd trả lời.
#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error { error_type: ErrorType, description: String },
    AuthMessage { auth_message_type: AuthMessageType, auth_message: String },
}

#[derive(Deserialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    /// Sai mật khẩu (hay PAM từ chối): đăng nhập lại được.
    AuthError,
    #[serde(other)]
    Error,
}

#[derive(Deserialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    /// Câu hỏi, câu trả lời hiện ra khi gõ.
    Visible,
    /// Câu hỏi, câu trả lời giấu đi (mật khẩu).
    Secret,
    Info,
    #[serde(other)]
    Error,
}

/// Tin dài quá mức này là hỏng (greetd không bao giờ gửi tin lớn như vậy).
const MAX_MESSAGE: usize = 1 << 20;

/// Gửi một tin. Bản JSON (có thể chứa mật khẩu) được xoá trắng sau khi gửi.
pub fn send(conn: &mut impl Write, request: &Request) -> io::Result<()> {
    // Cấp sẵn đủ chỗ để chuỗi không phải chuyển chỗ (để lại bản sao mật khẩu trong bộ nhớ).
    let mut msg = Vec::with_capacity(4096);
    msg.extend_from_slice(&[0; 4]);
    let result = serde_json::to_writer(&mut msg, request).map_err(io::Error::other).and_then(|()| {
        let len = u32::try_from(msg.len() - 4).map_err(|_| io::Error::other("tin quá dài"))?;
        msg[..4].copy_from_slice(&len.to_ne_bytes());
        conn.write_all(&msg)
    });
    platform::secret::wipe(&mut msg);
    result
}

/// Đọc một tin trả lời.
pub fn recv(conn: &mut impl Read) -> io::Result<Response> {
    let mut len = [0u8; 4];
    conn.read_exact(&mut len)?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("tin dài {len} byte")));
    }
    let mut body = vec![0u8; len];
    conn.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Đăng nhập không thành.
#[derive(Debug, PartialEq)]
pub enum Failure {
    /// PAM từ chối (sai mật khẩu, tài khoản bị khoá…): `message` là lời PAM nói thêm nếu có.
    Denied { message: Option<String> },
    /// PAM cần thêm bước mà màn hình này không làm được (đổi mật khẩu hết hạn…).
    Unsupported(String),
    /// Lỗi khác của greetd (không mở được phiên…).
    Other(String),
}

/// Một lần đăng nhập.
pub struct Login<'a> {
    pub user: &'a str,
    pub password: &'a str,
    /// Lệnh (từng tham số, chưa đặt trong dấu nháy) và biến môi trường của phiên sẽ mở.
    pub cmd: &'a [String],
    pub env: &'a [String],
}

/// Đặt một tham số trong dấu nháy shell. greetd không chạy thẳng `cmd` mà nối các phần bằng dấu cách
/// rồi chạy `/bin/sh -c "exec …"`, nên tham số có dấu cách, dấu nháy, `$`… phải được đặt trong nháy
/// để shell tách lại đúng như cũ. Chữ thường (tên lệnh, đường dẫn) giữ nguyên cho dễ đọc trong log.
pub fn shell_quote(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./=:,+@%".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// Số câu hỏi / thông báo tối đa của PAM trong một lần đăng nhập (chặn vòng lặp vô tận).
const MAX_ROUNDS: usize = 16;

/// Đăng nhập qua `conn`: `Ok(Ok(()))` là greetd đã nhận lệnh mở phiên (màn hình đăng nhập cần thoát
/// ngay). Không thành thì phiên dở dang được huỷ, đăng nhập lại được trên cùng kết nối.
///
/// `on_note` nhận ngay từng lời PAM nói trong lúc đăng nhập ("Place your finger on the fingerprint
/// reader"…), để màn hình hiện ra: lúc PAM chờ (máy quét vân tay chờ tới khoảng 30 giây mỗi lần) greetd
/// giữ phiên, không huỷ được, nên ít nhất người dùng biết đang chờ gì.
pub fn login<S: Read + Write>(conn: &mut S, login: &Login, on_note: &mut dyn FnMut(&str)) -> io::Result<Result<(), Failure>> {
    send(conn, &Request::CreateSession { username: login.user })?;
    let mut answered = false;
    let mut notes: Vec<String> = Vec::new();
    let mut authenticated = false;
    for _ in 0..MAX_ROUNDS {
        match recv(conn)? {
            Response::Success => {
                authenticated = true;
                break;
            }
            Response::Error { error_type, description } => {
                cancel(conn)?;
                return Ok(Err(match error_type {
                    ErrorType::AuthError => Failure::Denied { message: notes.pop() },
                    ErrorType::Error => Failure::Other(description),
                }));
            }
            Response::AuthMessage { auth_message_type, auth_message } => match auth_message_type {
                // Câu hỏi mật khẩu đầu tiên: trả lời bằng mật khẩu đã gõ.
                AuthMessageType::Secret if !answered => {
                    answered = true;
                    send(conn, &Request::PostAuthMessageResponse { response: Some(login.password) })?;
                }
                // Hỏi tiếp (đổi mật khẩu hết hạn, mã OTP…) hay hỏi câu hiện chữ: chưa làm được ở đây.
                AuthMessageType::Secret | AuthMessageType::Visible => {
                    cancel(conn)?;
                    let question = auth_message.trim().trim_end_matches(':').to_string();
                    return Ok(Err(Failure::Unsupported(question)));
                }
                AuthMessageType::Info | AuthMessageType::Error => {
                    let text = auth_message.trim();
                    if !text.is_empty() {
                        on_note(text);
                        notes.push(text.to_string());
                    }
                    send(conn, &Request::PostAuthMessageResponse { response: None })?;
                }
            },
        }
    }
    if !authenticated {
        cancel(conn)?;
        return Ok(Err(Failure::Other("PAM hỏi quá nhiều lần".into())));
    }
    let cmd: Vec<String> = login.cmd.iter().map(|a| shell_quote(a)).collect();
    send(conn, &Request::StartSession { cmd: &cmd, env: login.env })?;
    match recv(conn)? {
        Response::Success => Ok(Ok(())),
        Response::Error { description, .. } => {
            cancel(conn)?;
            Ok(Err(Failure::Other(description)))
        }
        Response::AuthMessage { .. } => {
            cancel(conn)?;
            Ok(Err(Failure::Other("greetd hỏi thêm sau khi đã đăng nhập".into())))
        }
    }
}

/// Huỷ phiên đang làm dở; greetd trả lời gì cũng được. Gọi cả lúc vừa kết nối: greetd không tự huỷ
/// phiên của màn hình đăng nhập trước nếu nó sập giữa lúc đăng nhập, và khi đó `create_session` đầu
/// tiên bị từ chối ("a session is already being configured").
pub fn cancel<S: Read + Write>(conn: &mut S) -> io::Result<()> {
    send(conn, &Request::CancelSession)?;
    recv(conn).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    fn raw(text: &str) -> Vec<u8> {
        let mut v = (text.len() as u32).to_ne_bytes().to_vec();
        v.extend_from_slice(text.as_bytes());
        v
    }

    #[test]
    fn requests_follow_the_protocol() {
        let mut out = Vec::new();
        send(&mut out, &Request::CreateSession { username: "me" }).unwrap();
        assert_eq!(out, raw(r#"{"type":"create_session","username":"me"}"#));
        let mut out = Vec::new();
        send(&mut out, &Request::PostAuthMessageResponse { response: None }).unwrap();
        assert_eq!(out, raw(r#"{"type":"post_auth_message_response","response":null}"#));
        let mut out = Vec::new();
        let (cmd, env) = (vec!["tre-session".to_string()], vec!["XDG_SESSION_TYPE=wayland".to_string()]);
        send(&mut out, &Request::StartSession { cmd: &cmd, env: &env }).unwrap();
        assert_eq!(out, raw(r#"{"type":"start_session","cmd":["tre-session"],"env":["XDG_SESSION_TYPE=wayland"]}"#));
        let mut out = Vec::new();
        send(&mut out, &Request::CancelSession).unwrap();
        assert_eq!(out, raw(r#"{"type":"cancel_session"}"#));
    }

    #[test]
    fn responses_are_read() {
        let read = |t: &str| recv(&mut raw(t).as_slice()).unwrap();
        assert_eq!(read(r#"{"type":"success"}"#), Response::Success);
        assert_eq!(
            read(r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#),
            Response::AuthMessage { auth_message_type: AuthMessageType::Secret, auth_message: "Password: ".into() }
        );
        assert_eq!(
            read(r#"{"type":"error","error_type":"auth_error","description":"pam_authenticate: AUTH_ERR"}"#),
            Response::Error { error_type: ErrorType::AuthError, description: "pam_authenticate: AUTH_ERR".into() }
        );
        // Loại lỗi lạ (bản greetd mới hơn): coi như lỗi chung.
        assert_eq!(
            read(r#"{"type":"error","error_type":"lạ","description":"x"}"#),
            Response::Error { error_type: ErrorType::Error, description: "x".into() }
        );
        assert!(recv(&mut [0xff, 0xff, 0xff, 0x7f].as_slice()).is_err(), "tin dài vô lý");
        assert!(recv(&mut raw("không phải json").as_slice()).is_err());
    }

    /// greetd giả: đọc từng tin, kiểm tra đúng tin mong đợi, trả lời theo kịch bản.
    fn fake_greetd(script: Vec<(&'static str, &'static str)>) -> (UnixStream, std::thread::JoinHandle<()>) {
        let (client, mut server) = UnixStream::pair().unwrap();
        let handle = std::thread::spawn(move || {
            for (expect, reply) in script {
                let mut len = [0u8; 4];
                server.read_exact(&mut len).unwrap();
                let mut body = vec![0u8; u32::from_ne_bytes(len) as usize];
                server.read_exact(&mut body).unwrap();
                assert_eq!(String::from_utf8(body).unwrap(), expect);
                server.write_all(&raw(reply)).unwrap();
            }
        });
        (client, handle)
    }

    const CREATE: &str = r#"{"type":"create_session","username":"datnt"}"#;
    const ASK: &str = r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#;
    const ANSWER: &str = r#"{"type":"post_auth_message_response","response":"bí \"mật\""}"#;
    const OK: &str = r#"{"type":"success"}"#;
    const START: &str = r#"{"type":"start_session","cmd":["tre-session"],"env":["XDG_SESSION_TYPE=wayland"]}"#;
    const CANCEL: &str = r#"{"type":"cancel_session"}"#;

    fn try_login(conn: &mut UnixStream) -> Result<(), Failure> {
        let (cmd, env) = (vec!["tre-session".to_string()], vec!["XDG_SESSION_TYPE=wayland".to_string()]);
        login(conn, &Login { user: "datnt", password: "bí \"mật\"", cmd: &cmd, env: &env }, &mut |_| {}).unwrap()
    }

    #[test]
    fn right_password_starts_the_session() {
        let (mut conn, server) = fake_greetd(vec![(CREATE, ASK), (ANSWER, OK), (START, OK)]);
        assert_eq!(try_login(&mut conn), Ok(()));
        server.join().unwrap();
    }

    #[test]
    fn wrong_password_cancels_and_keeps_pam_notes() {
        let info = r#"{"type":"auth_message","auth_message_type":"error","auth_message":"The account is locked due to 3 failed logins."}"#;
        let deny = r#"{"type":"error","error_type":"auth_error","description":"pam_authenticate: AUTH_ERR"}"#;
        let ack = r#"{"type":"post_auth_message_response","response":null}"#;
        let (mut conn, server) = fake_greetd(vec![(CREATE, ASK), (ANSWER, info), (ack, deny), (CANCEL, OK)]);
        assert_eq!(
            try_login(&mut conn),
            Err(Failure::Denied { message: Some("The account is locked due to 3 failed logins.".into()) })
        );
        server.join().unwrap();
    }

    #[test]
    fn a_second_question_is_not_answered_with_the_password() {
        let again = r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"New password: "}"#;
        let (mut conn, server) = fake_greetd(vec![(CREATE, ASK), (ANSWER, again), (CANCEL, OK)]);
        assert_eq!(try_login(&mut conn), Err(Failure::Unsupported("New password".into())));
        server.join().unwrap();
    }

    #[test]
    fn session_start_errors_are_reported() {
        let fail = r#"{"type":"error","error_type":"error","description":"could not start"}"#;
        let (mut conn, server) = fake_greetd(vec![(CREATE, ASK), (ANSWER, OK), (START, fail), (CANCEL, OK)]);
        assert_eq!(try_login(&mut conn), Err(Failure::Other("could not start".into())));
        server.join().unwrap();
    }

    #[test]
    fn session_command_survives_greetds_shell() {
        assert_eq!(shell_quote("/usr/lib/tre/login-shell"), "/usr/lib/tre/login-shell");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
        // Chạy đúng như greetd: nối bằng dấu cách, `sh -c "exec …"`; mỗi tham số phải ra nguyên vẹn.
        let args = ["printf", "<%s>\n", "a b", "it's", "$HOME", "\"x\"", "a;b", "", "*"];
        let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
        let out = std::process::Command::new("/bin/sh").arg("-c").arg(format!("exec {}", quoted.join(" "))).output().unwrap();
        let expected: String = args[2..].iter().map(|a| format!("<{a}>\n")).collect();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }

    #[test]
    fn quoted_session_command_is_sent() {
        let start = r#"{"type":"start_session","cmd":["sh","-c","'a; b'"],"env":[]}"#;
        let (mut conn, server) = fake_greetd(vec![(CREATE, OK), (start, OK)]);
        let cmd = vec!["sh".to_string(), "-c".to_string(), "a; b".to_string()];
        assert_eq!(login(&mut conn, &Login { user: "datnt", password: "", cmd: &cmd, env: &[] }, &mut |_| {}).unwrap(), Ok(()));
        server.join().unwrap();
    }

    #[test]
    fn pam_notes_are_passed_on_while_logging_in() {
        let finger = r#"{"type":"auth_message","auth_message_type":"info","auth_message":"Place your finger on the fingerprint reader"}"#;
        let ack = r#"{"type":"post_auth_message_response","response":null}"#;
        let (mut conn, server) = fake_greetd(vec![(CREATE, finger), (ack, OK), (START, OK)]);
        let (cmd, env) = (vec!["tre-session".to_string()], vec!["XDG_SESSION_TYPE=wayland".to_string()]);
        let mut seen = Vec::new();
        let r = login(&mut conn, &Login { user: "datnt", password: "", cmd: &cmd, env: &env }, &mut |t| seen.push(t.to_string()));
        assert_eq!(r.unwrap(), Ok(()));
        assert_eq!(seen, ["Place your finger on the fingerprint reader"]);
        server.join().unwrap();
    }

    #[test]
    fn leftover_session_is_cancelled_on_connect() {
        let (mut conn, server) = fake_greetd(vec![(CANCEL, OK), (CREATE, ASK), (ANSWER, OK), (START, OK)]);
        cancel(&mut conn).unwrap();
        assert_eq!(try_login(&mut conn), Ok(()));
        server.join().unwrap();
    }

    #[test]
    fn accounts_without_password_log_in_directly() {
        let (mut conn, server) = fake_greetd(vec![(CREATE, OK), (START, OK)]);
        assert_eq!(try_login(&mut conn), Ok(()));
        server.join().unwrap();
    }
}
