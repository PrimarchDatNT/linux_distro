//! Mật khẩu đang gõ: xoá trắng bộ nhớ khi bỏ đi, để không còn bản sao trong bộ nhớ của chương trình.

/// Ghi đè bằng số 0 (trình biên dịch không được bỏ qua bước này).
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        // An toàn: ghi vào vùng nhớ hợp lệ; write_volatile để trình biên dịch không bỏ qua.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// Xoá trắng rồi làm rỗng một chuỗi.
pub fn wipe_string(s: &mut String) {
    // An toàn: ghi 0 vào các byte hiện có, chuỗi vẫn là UTF-8 hợp lệ trước khi bị cắt về rỗng.
    wipe(unsafe { s.as_bytes_mut() });
    s.clear();
}

/// Mật khẩu đang gõ. Cấp sẵn chỗ để chuỗi không phải chuyển chỗ (để lại bản sao cũ trong bộ nhớ),
/// và xoá trắng mỗi khi bỏ đi.
pub struct Secret(String);

impl Default for Secret {
    fn default() -> Self {
        Self::new()
    }
}

impl Secret {
    pub fn new() -> Self {
        Self(String::with_capacity(256))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn chars(&self) -> usize {
        self.0.chars().count()
    }

    pub fn push_str(&mut self, s: &str) {
        self.0.push_str(s);
    }

    /// Bỏ ký tự cuối, xoá trắng các byte của nó.
    pub fn pop(&mut self) {
        let old = self.0.len();
        if self.0.pop().is_some() {
            let new = self.0.len();
            // An toàn: các byte [new, old) vẫn nằm trong vùng đã cấp của chuỗi.
            unsafe {
                let p = self.0.as_mut_vec().as_mut_ptr();
                for i in new..old {
                    std::ptr::write_volatile(p.add(i), 0);
                }
            }
        }
    }

    pub fn clear(&mut self) {
        wipe_string(&mut self.0);
    }

    /// Lấy mật khẩu ra (để kiểm tra), để lại một chuỗi rỗng.
    pub fn take(&mut self) -> String {
        std::mem::replace(&mut self.0, String::with_capacity(256))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_edits() {
        let mut s = Secret::new();
        s.push_str("mậtk");
        assert_eq!(s.chars(), 4);
        s.pop();
        assert_eq!(s.chars(), 3);
        assert_eq!(s.take(), "mật");
        assert!(s.is_empty());
        let mut t = String::from("abc");
        wipe_string(&mut t);
        assert!(t.is_empty());
    }
}
