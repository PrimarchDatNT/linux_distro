# linux_distro

Distro nhẹ dựa trên CachyOS, phần riêng là giao diện: một thanh bar và hai desktop.

- **Desktop 1**: mọi cửa sổ toàn màn hình, chuyển qua lại bằng tab trên thanh bar.
- **Desktop 2**: một vùng cố định tự chia ô cho cửa sổ mới, kéo khe giữa hai ô để chỉnh tỉ lệ.

Giao diện dùng bảng màu "Materia Manjaro" (giống Ghostty) và font RobotoMono Nerd Font.

## Cấu trúc

```
crates/
  layout/   Thư viện thuần Rust: Desktop 1 (Tabs) và cây chia ô Desktop 2 (TileTree).
            Không phụ thuộc giao diện hay compositor, có test. Sau này bản fork niri
            có thể dùng thẳng crate này để xếp cửa sổ thật.
  shell/    App iced 0.14: thanh bar + hai desktop. Hiện chạy ở chế độ xem trước
            (cửa sổ app là giả lập), chạy được trên macOS lẫn Linux. Mọi chữ được vẽ bằng
            textrender theo kiểu mặc định (widget `Label` trong typeset.rs), không qua cosmic-text.
  textrender/  Bộ render chữ: ghép chữ HarfRust → dựng nét + hinting Skrifa → tô điểm
            ảnh zeno (xám hoặc điểm con RGB) → trộn màu sRGB hoặc tuyến tính, có làm đậm nét.
  font-lab/ Công cụ xuất ảnh so sánh các kiểu render với tiếng Việt.
  compositor/  Compositor Wayland tự viết trên Smithay 0.7 (khung từ ví dụ smallvil), xếp cửa
            sổ bằng crate layout, hỗ trợ layer-shell. Chỉ chạy trên Linux.
  bar/      Thanh bar thật: client layer-shell (smithay-client-toolkit), tự vẽ bằng CPU với
            textrender. `bar --preview anh.png` xuất ảnh xem trước, chạy được cả trên macOS.
  ipc/      Giao thức compositor ↔ bar: mỗi dòng một tin JSON qua Unix socket.
prototype/  Bản mô phỏng HTML ban đầu, mở bằng trình duyệt.
```

## Compositor

Compositor là phần quản lý cửa sổ thật: nhận cửa sổ từ app, quyết định vị trí và kích thước,
vẽ lên màn hình, chuyển bàn phím/chuột cho đúng app. Tự viết trên Smithay; khi cần sẽ tham khảo
code của niri.

Đã có:

- Chạy lồng trong một cửa sổ (backend winit) trên một desktop Linux có sẵn.
- Desktop 1 và Desktop 2 xếp cửa sổ bằng `layout::Tabs` và `layout::TileTree`, cùng luật với shell.
- Báo app biết nó đang được xếp sát cạnh (tiled) để app bỏ bóng đổ, bo góc.
- Bấm chuột vào cửa sổ để chọn.
- Kéo khe giữa hai ô ở Desktop 2 để đổi tỉ lệ: con trỏ đổi thành mũi tên co giãn, khe hiện vạch
  xanh, cửa sổ hai bên co giãn ngay khi kéo (mỗi ô giữ tối thiểu 120 px). Bấm đúp vào khe để chia
  đều hai ô đó.
- Menu của app (chuột phải, menu thả xuống) giữ chuột và bàn phím: bấm ra ngoài thì menu đóng,
  phím mũi tên và Enter đi vào menu.
- Xin app không tự vẽ thanh tiêu đề và viền (xdg-decoration, chế độ server-side) để các ô gọn.
  App GTK vẫn tự vẽ, nhưng bỏ bóng đổ và bo góc nhờ trạng thái tiled.
- Layer-shell: thanh bar giữ riêng dải trên cùng, cửa sổ xếp vào phần còn lại (tính từ vùng
  bar giữ, không cố định). Không có bar thì cửa sổ dùng cả màn hình.
- IPC cho bar: compositor mở socket `$XDG_RUNTIME_DIR/linux-distro-<wayland>.sock`, đặt đường dẫn
  vào biến `LINUX_DISTRO_SOCKET`, gửi danh sách cửa sổ mỗi khi có thay đổi (mở, đóng, đổi tiêu đề,
  đổi desktop) và nhận lệnh từ bar: chuyển desktop, chọn cửa sổ, đóng cửa sổ, mở terminal.
- Tự mở thanh bar nằm cạnh file chạy của compositor.

Chạy trên Linux (cần một phiên desktop đồ hoạ, và một terminal Wayland như foot hoặc alacritty):

```sh
cargo build -p bar && cargo run -p compositor   # phím chính là Alt, vì desktop bên ngoài giữ Super
cargo run -p compositor -- --mod super          # dùng phím Super
cargo run -p compositor -- -c foot              # mở sẵn một app
cargo run -p compositor -- --no-bar             # không mở thanh bar
```

Thanh bar: bấm nút 1/2 để chuyển desktop, bấm tab để chọn cửa sổ, bấm biểu tượng đóng trên tab,
bấm `+` để mở terminal.

Phím tắt (giữ phím chính): `1`/`2` chuyển desktop, `Enter` mở terminal, `W`/`Q` đóng cửa sổ,
`M` chuyển cửa sổ sang desktop kia, mũi tên chuyển tab hoặc chuyển ô, `R` chia đều, `P` đổi kiểu
chia, `Shift+E` thoát.

Kiểm tra biên dịch cho Linux ngay trên Mac:

```sh
rustup target add aarch64-unknown-linux-gnu
cargo check -p compositor -p bar --target aarch64-unknown-linux-gnu
cargo run -p bar -- --preview target/bar.png   # xem bar trông thế nào, không cần Linux
```

Các mốc tiếp theo:

1. ~~Thanh bar thật (layer-shell)~~ và ~~kênh IPC compositor ↔ bar~~: đã làm.
2. ~~Kéo khe chỉnh tỉ lệ, popup grab, xdg-decoration~~: đã làm.
3. **Chạy thẳng trên phần cứng**: backend udev/DRM, libinput, libseat, nhiều màn hình.
4. **Gõ tiếng Việt**: text-input-v3 và input-method-v2 cho fcitx5.
5. **App X11** qua XWayland.

## Chạy

```sh
cargo run -p shell                  # mở bản xem trước
cargo test --workspace              # chạy toàn bộ test
cargo run -p font-lab --release     # xuất ảnh so sánh vào target/font-lab/
cargo run -p font-lab --release -- --font duong/dan/font.ttf   # thêm font khác
```

## Bộ render chữ

`font-lab` xuất cho mỗi font ba ảnh: nền tối, nền sáng, và một từ phóng to 8 lần để soi từng
điểm ảnh. Mỗi ảnh so sánh 6 kiểu render:

| Kiểu | Hinting | Khử răng cưa | Vị trí | Trộn màu | Làm đậm |
|---|---|---|---|---|---|
| 1. Thô | không | xám | làm tròn | sRGB | không |
| 2. Kiểu Linux mặc định | đầy đủ | xám | làm tròn | sRGB | không |
| 3. Kiểu Windows (ClearType) | đầy đủ | điểm con RGB | làm tròn | sRGB | không |
| 4. Kiểu macOS | không | xám | lẻ 1/4 px | tuyến tính | 0.1 px |
| 5. Đề xuất, xám | nhẹ | xám | lẻ 1/4 px | tuyến tính | 0.06 px |
| 6. Đề xuất, điểm con RGB | nhẹ | điểm con RGB | lẻ 1/4 px | tuyến tính | không |

Xem ảnh ở tỉ lệ 100% (Cmd+0 trong Preview); phóng to thu nhỏ sẽ làm mất khác biệt. Mọi thiết lập
nằm trong `textrender::Settings`, chỉnh rồi chạy lại `font-lab` để so sánh.

**Kiểu mặc định của distro là kiểu 5** (`Settings::RECOMMENDED`). Shell dùng đúng thiết lập này:
mỗi đoạn chữ được render thành ảnh độ phủ ở độ phân giải thật của màn hình (có tính tỉ lệ
Retina), tô màu, rồi iced vẽ ảnh đó. Shell tắt tính năng `web-colors` của iced để GPU trộn màu
tuyến tính, khớp với cách trộn của kiểu 5. Máy chưa cài RobotoMono Nerd Font Propo thì shell
quay về chữ mặc định của iced.

Phím tắt trong bản xem trước (trên máy thật sẽ đi kèm phím Super):

| Phím | Việc |
|---|---|
| `1` `2` | Chuyển Desktop 1 / Desktop 2 |
| `←` `→` | Desktop 1: tab trước/sau. Desktop 2: sang ô trái/phải |
| `↑` `↓` | Desktop 2: sang ô trên/dưới |
| `N` | Mở cửa sổ mới |
| `W` | Đóng cửa sổ đang chọn |
| `M` | Chuyển cửa sổ sang desktop kia |
| `R` | Chia đều các ô ở Desktop 2 |
| `P` | Đổi kiểu chia: thông minh / cột chính + phụ |

Kéo khe giữa hai ô để đổi tỉ lệ, bấm đúp vào khe để chia đều hai ô đó.

## Luật chia ở Desktop 2 (kiểu thông minh)

1. Chia đôi ô đang chọn theo cạnh dài hơn: ô ngang thì cửa sổ mới vào bên phải, ô đứng thì vào bên dưới.
2. Ô đang chọn quá nhỏ (ô mới dưới 300×200) thì chia ô lớn nhất.
3. Không còn ô nào đủ lớn thì cửa sổ mới thành tab trong ô đang chọn.
4. Đóng cửa sổ thì ô bên cạnh nở ra lấp chỗ, tỉ lệ đã kéo ở các ô khác giữ nguyên.

## Việc tiếp theo

1. **Compositor tự viết**: xem các mốc ở mục Compositor phía trên.
2. **Thanh bar**: thêm khay hệ thống, âm lượng, pin, mạng.
3. **Cho app GTK/Qt khớp kiểu chữ.** Shell đã dùng kiểu 5; app ngoài vẫn dùng FreeType, cần một
   gói cấu hình fontconfig (hintslight, khử răng cưa xám, làm đậm nét) để trông gần giống.
4. **Đóng gói**: PKGBUILD cho shell và cấu hình, repo pacman riêng, ISO dựa trên CachyOS.

## Ghi chú

- Font: shell tìm "RobotoMono Nerd Font Propo" trong font hệ thống. Máy chưa cài thì chữ
  vẫn hiện bằng font khác, nhưng biểu tượng Nerd Font sẽ thành ô vuông.
- Giấy phép: chưa chọn. Nếu fork niri (GPL-3.0) thì phần đó phải theo GPL-3.0.
