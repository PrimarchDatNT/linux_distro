//! Cách khử răng cưa cho chữ của TRE (thanh bar, thanh tiêu đề, màn khoá, màn đăng nhập), theo cách
//! xếp điểm con mà màn hình báo qua DRM. Mặc định chữ vẽ theo điểm con R, G, B xếp ngang như
//! terminal của Zed (`textrender::Settings::ZED_LCD`); màn xếp B, G, R thì đổi kênh, màn xếp dọc
//! (xoay đứng) thì khử răng cưa xám. Kết quả đặt vào biến `TRE_TEXT_AA` mà `textrender` đọc.

/// Cách xếp điểm con của một màn hình.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subpixels {
    HorizontalRgb,
    HorizontalBgr,
    Vertical,
    /// Màn không báo, hoặc không có điểm con (OLED, máy chiếu): như Zed, coi là R, G, B ngang.
    Unknown,
}

/// Giá trị `TRE_TEXT_AA` cho màn `subpixels`; `None` là giữ mặc định (R, G, B ngang).
pub fn env_value(subpixels: Subpixels) -> Option<&'static str> {
    match subpixels {
        Subpixels::HorizontalBgr => Some("bgr"),
        Subpixels::Vertical => Some("gray"),
        Subpixels::HorizontalRgb | Subpixels::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unusual_screens_change_the_default() {
        assert_eq!(env_value(Subpixels::HorizontalRgb), None);
        assert_eq!(env_value(Subpixels::Unknown), None);
        assert_eq!(env_value(Subpixels::HorizontalBgr), Some("bgr"));
        assert_eq!(env_value(Subpixels::Vertical), Some("gray"));
        // textrender hiểu các giá trị này.
        for v in ["bgr", "gray"] {
            assert_ne!(textrender::Settings::parse(Some(v), None, None), textrender::Settings::RECOMMENDED);
        }
    }
}
