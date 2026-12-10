# Ghi chú cho người (và agent) làm tiếp trên tre-de

## Bài học: UI tự vẽ bằng CPU phải vẽ lại theo thành phần

Bar, trung tâm điều khiển, menu, bảng mức vẽ bằng CPU (textrender) rồi gửi ảnh wl_shm. Vẽ cả một bảng
tốn ~16 ms trên desktop nhưng ~35–51 ms trên máy yếu (HP i5-2450M), dài hơn khoảng cách giữa hai sự
kiện rê chuột. Vụ thanh âm lượng lag trên HP (0.44.1) cho thấy:

- **Mỗi thành phần có state riêng, như composable của Compose.** State nào đổi thì chỉ vẽ lại vùng của
  thành phần đọc state đó và chỉ báo compositor đổi vùng đó (`damage_buffer`). Không vẽ lại cả bảng
  theo mỗi sự kiện. Cách làm sẵn ở `crates/bar/src/ui/panel/mod.rs`: `Component`, `Slot`,
  `redraw_component`; app giữ ảnh đang hiện (`PanelFrame`) và `PanelDirty` (Clean / Components / Full).
- **Một state có thể được đọc ở nhiều chỗ.** Nhiệt độ Night Light hiện ở cả thanh trượt lẫn dòng trạng
  thái "On · 4500K": đổi nhiệt độ phải vẽ lại cả hai thành phần.
- **Vẽ một lần sau loạt sự kiện đang chờ** (`flush_panel` sau `dispatch`), không vẽ trong từng handler.
- **Giá trị người dùng đang kéo là nguồn đúng.** Mức đọc lại từ máy (`wpctl`) hay compositor báo lại giữa
  lúc kéo là mức của lần đặt trước: giữ mức đang kéo thêm 1 giây (`media_hold`, `night_hold`), không để
  nó kéo thanh lùi. Backend báo về không có gì mới thì không vẽ gì.
- **Chỉ vẽ phần thật sự đổi ở mọi nơi:** thanh bar chỉ vẽ lại khi biểu tượng loa đổi nấc; compositor
  chỉ đổi Night Light (thanh bar không hiện nó) thì không vẽ lại thanh bar.

Thêm một thành phần mới: vẽ nó bằng một hàm riêng gọi `p.component(Component::X, y)`, thêm vùng của nó
vào `Slot::rect` (không chạm hàng trên dưới), thêm vào `redraw_component`, và thêm ca vào test
`redrawn_component_matches_full_draw`.

## Kiểm và đo

- **Test đối chiếu từng điểm ảnh:** vẽ riêng một thành phần lên ảnh cũ phải ra đúng như vẽ lại cả bảng
  (cả ảnh BGRA đã bo góc), ở tỉ lệ 1; 1,25; 1,5; 2. Test này bắt được state đọc ở hai chỗ nói trên.
- **Đo trên máy yếu, không chỉ desktop.** Desktop nhanh gấp ~3 lần HP nên lag không lộ ra ở đây. Cách đo
  đã dùng: thêm tạm vòng lặp có `TRE_BENCH` vào `preview_panel` (`crates/bar/src/main.rs`), dựng
  `cargo build --release -p bar`, chép `target/release/bar` sang HP, chạy
  `TRE_BENCH=60 ./bar --preview-panel /tmp/p.png --scale 1`, xong thì bỏ đoạn đo (không commit).
- Số đo ở 0.44.1 trên HP: vẽ cả bảng ~35 ms, vẽ riêng thanh âm lượng 1,6 ms (gồm chép ảnh gửi
  compositor), bo góc cả bảng 1,5 ms (trước là 16,8 ms vì tính khoảng cách cho từng điểm ảnh).
