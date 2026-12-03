//! Người dùng đăng nhập được: tài khoản thường trong `/etc/passwd` (UID trong khoảng `UID_MIN` …
//! `UID_MAX` của `/etc/login.defs`, shell không phải `nologin` / `false`).

/// Một người dùng.
#[derive(Clone, Debug, PartialEq)]
pub struct User {
    /// Tên đăng nhập.
    pub login: String,
    /// Họ tên (phần đầu của trường GECOS), không có thì tên đăng nhập.
    pub name: String,
}

/// Khoảng UID của tài khoản thường theo `login.defs` (mặc định 1000 … 60000).
pub fn uid_range(login_defs: &str) -> (u32, u32) {
    let value = |key: &str| {
        login_defs.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next() == Some(key)).then(|| words.next()).flatten().and_then(|v| v.parse().ok())
        })
    };
    (value("UID_MIN").unwrap_or(1000), value("UID_MAX").unwrap_or(60000))
}

/// Tài khoản thường trong nội dung `/etc/passwd`, theo thứ tự trong file.
pub fn parse_passwd(passwd: &str, (min, max): (u32, u32)) -> Vec<User> {
    passwd
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let [login, _, uid, _, gecos, _, shell] = f.as_slice() else { return None };
            let uid: u32 = uid.parse().ok()?;
            let no_login = shell.ends_with("/nologin") || shell.ends_with("/false") || shell.is_empty();
            if login.is_empty() || !(min..=max).contains(&uid) || no_login {
                return None;
            }
            let full = gecos.split(',').next().unwrap_or("").trim();
            let name = if full.is_empty() { login.to_string() } else { full.to_string() };
            Some(User { login: login.to_string(), name })
        })
        .collect()
}

/// Người dùng của máy này.
pub fn load() -> Vec<User> {
    let defs = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    parse_passwd(&passwd, uid_range(&defs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_accounts_only() {
        let passwd = "root:x:0:0::/root:/usr/bin/bash\n\
                      greeter:x:954:954:greetd greeter user:/:/bin/bash\n\
                      datnt:x:1000:1000:Minh Anh,,,:/home/datnt:/usr/bin/zsh\n\
                      khach:x:1001:1001::/home/khach:/bin/bash\n\
                      tam:x:1002:1002::/home/tam:/usr/bin/nologin\n\
                      nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin\n\
                      hong\n";
        let users = parse_passwd(passwd, (1000, 60000));
        assert_eq!(
            users,
            [User { login: "datnt".into(), name: "Minh Anh".into() }, User { login: "khach".into(), name: "khach".into() }]
        );
    }

    #[test]
    fn uid_range_from_login_defs() {
        assert_eq!(uid_range("# UID_MIN 5\nUID_MIN\t\t 1000\nUID_MAX 60000\nSYS_UID_MIN 500\n"), (1000, 60000));
        assert_eq!(uid_range("UID_MIN 2000\n"), (2000, 60000));
        assert_eq!(uid_range(""), (1000, 60000));
    }
}
