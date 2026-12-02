//! Mã QR cho một mục chữ trong lịch sử clipboard (như trang mã vạch của Klipper, chỉ QR), dùng
//! qrcodegen của Nayuki. Quét bằng điện thoại để chuyển chữ, đường link sang máy khác.

use qrcodegen::{QrCode, QrCodeEcc};

/// Viền trắng quanh mã (số ô), theo chuẩn QR.
pub const BORDER: usize = 4;

/// Ma trận ô của một mã QR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    /// Số ô mỗi cạnh (chưa tính viền).
    pub size: usize,
    dark: Vec<bool>,
}

impl Qr {
    /// Mã QR cho `text`: sửa lỗi mức trung bình, chữ dài quá thì hạ xuống mức thấp để chứa được
    /// nhiều hơn. Dài quá cả mức thấp (khoảng 2.900 byte) thì `None`.
    pub fn encode(text: &str) -> Option<Self> {
        let code = QrCode::encode_text(text, QrCodeEcc::Medium).or_else(|_| QrCode::encode_text(text, QrCodeEcc::Low)).ok()?;
        let size = code.size() as usize;
        let dark = (0..size * size).map(|i| code.get_module((i % size) as i32, (i / size) as i32)).collect();
        Some(Self { size, dark })
    }

    /// Ô (`x`, `y`) là ô đen (ngoài mã thì trắng).
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }

    /// Số ô mỗi cạnh kể cả viền trắng.
    pub fn full_size(&self) -> usize {
        self.size + 2 * BORDER
    }

    /// Ảnh xám (mỗi ô `px` × `px` điểm ảnh, kèm viền trắng): 0 là đen, 255 là trắng.
    pub fn gray(&self, px: usize) -> (usize, Vec<u8>) {
        let side = self.full_size() * px;
        let mut out = vec![255u8; side * side];
        for y in 0..self.size {
            for x in 0..self.size {
                if self.dark(x, y) {
                    for dy in 0..px {
                        let row = (y + BORDER) * px + dy;
                        let start = row * side + (x + BORDER) * px;
                        out[start..start + px].fill(0);
                    }
                }
            }
        }
        (side, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_text_and_rejects_huge_text() {
        let qr = Qr::encode("https://github.com/PrimarchDatNT/linux_distro").unwrap();
        assert!(qr.size >= 21 && qr.size % 4 == 1, "cỡ QR luôn là 4k + 17");
        // Ba ô định vị ở các góc: góc trên trái luôn đen.
        assert!(qr.dark(0, 0) && qr.dark(6, 0) && !qr.dark(7, 0));
        assert!(!qr.dark(qr.size, 0), "ngoài mã là trắng");
        let (side, pixels) = qr.gray(2);
        assert_eq!(side, qr.full_size() * 2);
        assert_eq!(pixels[0], 255, "viền trắng");
        assert_eq!(pixels[(BORDER * 2) * side + BORDER * 2], 0, "ô đen đầu tiên");
        assert!(Qr::encode(&"x".repeat(5000)).is_none());
        assert!(Qr::encode("tiếng Việt có dấu").is_some());
    }
}
