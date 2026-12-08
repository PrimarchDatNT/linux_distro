# xwayland-satellite có vá

Gói TRE dựng xwayland-satellite (MPL-2.0, https://github.com/Supreeeme/xwayland-satellite) ở commit
ghim trong `packaging/arch/PKGBUILD` (`_satellite`), áp các bản vá ở đây theo thứ tự tên, rồi cài vào
`/usr/lib/tre/xwayland-satellite`. Compositor dùng bản này trước bản trong `PATH`
(`crates/compositor/src/services/xwayland.rs`).

Lý do: bản gốc chỉ nhận yêu cầu toàn màn hình của app X11, bỏ qua phóng to và thu nhỏ, nên nút phóng
to / thu nhỏ do app X11 tự vẽ (Android Studio, app JetBrains, VLC…) không làm gì ở Desktop 3.

- `0001`: PR upstream #546 (chưa merge): phóng to / thu nhỏ theo EWMH, kéo thanh tiêu đề với nút 0.
- `0002`: đọc trạng thái phóng to app ghi sẵn trước khi hiện cửa sổ (Java mở lại khung đang phóng to).
- `0003`: `WM_STATE` là IconicState sau khi thu nhỏ, về NormalState khi compositor kích hoạt lại cửa sổ
  (Java mới xin thu nhỏ được lần nữa).

Đổi commit ghim: kiểm các bản vá còn áp được và test của satellite qua (`check()` của PKGBUILD chạy
`cargo test`, cần Xwayland). PR #546 được merge thì bỏ `0001` và sửa `0003` cho khớp.
