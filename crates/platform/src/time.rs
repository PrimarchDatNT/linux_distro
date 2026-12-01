//! Giờ và ngày hiện trên giao diện (tiếng Anh, như mọi chữ trên giao diện DE).

use chrono::{Datelike, Local};

pub const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
pub const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Giờ hiện tại, ví dụ "09:41".
pub fn clock() -> String {
    Local::now().format("%H:%M").to_string()
}

/// Ví dụ "Monday, November 30".
pub fn date_line(date: &impl Datelike) -> String {
    let day = DAYS[date.weekday().num_days_from_monday() as usize];
    format!("{day}, {} {}", MONTHS[date.month0() as usize], date.day())
}

/// Ngày hôm nay, ví dụ "Monday, November 30".
pub fn today() -> String {
    date_line(&Local::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_line_names_day_and_month() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        assert_eq!(date_line(&d), "Monday, November 30");
    }
}
