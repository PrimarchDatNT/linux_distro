//! Lịch tháng của trung tâm điều khiển (tuần bắt đầu từ thứ Hai).

use chrono::{Datelike, Duration, NaiveDate};

/// Tháng lệch `offset` tháng so với ngày `today`: (năm, tháng).
pub fn shifted_month(today: NaiveDate, offset: i32) -> (i32, u32) {
    let m = today.year() * 12 + today.month0() as i32 + offset;
    (m.div_euclid(12), m.rem_euclid(12) as u32 + 1)
}

/// 42 ô của lịch tháng (6 hàng × 7 cột, tuần bắt đầu từ thứ Hai): ngày và có thuộc tháng đang xem.
pub fn month_grid(year: i32, month: u32) -> Vec<(NaiveDate, bool)> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("tháng hợp lệ");
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    (0..42)
        .map(|i| {
            let d = start + Duration::days(i);
            (d, d.month() == month)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_grid_starts_on_monday() {
        // 1/11/2026 là Chủ Nhật: lưới bắt đầu từ thứ Hai 26/10.
        let grid = month_grid(2026, 11);
        assert_eq!(grid.len(), 42);
        assert_eq!(grid[0], (NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(), false));
        assert_eq!(grid[6], (NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(), true));
        assert_eq!(grid.iter().filter(|(_, inside)| *inside).count(), 30);
    }

    #[test]
    fn shifting_months_crosses_years() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        assert_eq!(shifted_month(d, 0), (2026, 11));
        assert_eq!(shifted_month(d, 2), (2027, 1));
        assert_eq!(shifted_month(d, -11), (2025, 12));
    }
}
